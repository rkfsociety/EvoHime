use super::*;

#[path = "ipc_bridge_hive_usage.rs"]
mod hive_usage;

/// A delegated role belongs to the task whose ID prefixes its generated ID.
fn hive_task_is_same_or_child(id: &str, parent: &str) -> bool {
    id == parent
        || id
            .strip_prefix(parent)
            .is_some_and(|suffix| suffix.starts_with(":role-"))
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct HiveRequestLimitsUpdate {
    #[serde(default)]
    primary_profile: Option<String>,
    #[serde(default)]
    fallback_profile: Option<String>,
    #[serde(default)]
    primary_model: Option<String>,
    #[serde(default)]
    primary_model_provided: bool,
    #[serde(default)]
    fallback_model: Option<String>,
    #[serde(default)]
    fallback_model_provided: bool,
    primary_limits: evohime_model_gateway::ProviderLimits,
    #[serde(default)]
    hive_request_interval_ms: Option<u64>,
    fallback_limits: evohime_model_gateway::ProviderLimits,
    primary_token_quota: u64,
    fallback_token_quota: u64,
    primary_quota_reset_utc_midnight: bool,
    fallback_quota_reset_utc_midnight: bool,
    #[serde(default)]
    primary_reset_schedule: Option<evohime_model_gateway::config::LimitResetSchedule>,
    #[serde(default)]
    fallback_reset_schedule: Option<evohime_model_gateway::config::LimitResetSchedule>,
    #[serde(default)]
    primary_model_token_weights: Option<
        std::collections::BTreeMap<String, evohime_hive_contract::settings::HiveModelTokenWeights>,
    >,
    #[serde(default)]
    fallback_model_token_weights: Option<
        std::collections::BTreeMap<String, evohime_hive_contract::settings::HiveModelTokenWeights>,
    >,
}

impl IpcBridge {
    /// Validates and persists the list of external project directories watched by Hive.
    pub(crate) async fn save_watched_repositories(&self, value: &str) -> Result<Vec<u8>, String> {
        let mut settings = self.journal.hive_settings().await?;
        let previous = settings.external_watched_repositories();
        let trimmed = value.trim();
        let parsed: Vec<String> = if trimmed.is_empty() {
            Vec::new()
        } else {
            match serde_json::from_str::<Vec<String>>(trimmed) {
                Ok(items) => items,
                Err(error) => {
                    return serde_json::to_vec(&serde_json::json!({
                        "accepted": false,
                        "setting_key": "watched_repositories",
                        "watched_repositories": previous,
                        "error_code": format!("invalid watched_repositories payload: {error}"),
                    }))
                    .map_err(|serialization_error| serialization_error.to_string());
                }
            }
        };
        let mut normalized = Vec::with_capacity(parsed.len());
        for item in parsed {
            let candidate = item.trim();
            if candidate.is_empty()
                || normalized.iter().any(|existing: &String| {
                    crate::hive_settings::paths_refer_to_same_repo(existing, candidate)
                })
            {
                continue;
            }
            // Existing projects may have moved or be on an offline drive.
            // Validate new registrations on selection while preserving old IDs.
            let already_registered = previous.iter().any(|existing| {
                crate::hive_settings::paths_refer_to_same_repo(existing, candidate)
            });
            if !already_registered {
                if let Err(error) = crate::hive_settings::validate_project_directory(candidate) {
                    return serde_json::to_vec(&serde_json::json!({
                        "accepted": false,
                        "setting_key": "watched_repositories",
                        "watched_repositories": previous,
                        "error_code": error.to_string(),
                    }))
                    .map_err(|serialization_error| serialization_error.to_string());
                }
            }
            normalized.push(candidate.to_owned());
        }
        settings.watched_repositories = normalized;
        let existing_projects = std::mem::take(&mut settings.projects);
        let mut next_projects = Vec::with_capacity(settings.watched_repositories.len());
        for repo in &settings.watched_repositories {
            if let Some(existing) = existing_projects
                .iter()
                .find(|project| crate::hive_settings::paths_refer_to_same_repo(&project.path, repo))
            {
                next_projects.push(existing.clone());
            } else {
                let permissions = settings
                    .project_permissions
                    .iter()
                    .find(|(path, _)| crate::hive_settings::paths_refer_to_same_repo(path, repo))
                    .map(|(_, perms)| *perms)
                    .unwrap_or_default();
                let canonical = crate::hive_settings::canonicalize_project_path(repo);
                let target_path = if canonical.is_empty() {
                    repo.clone()
                } else {
                    canonical
                };
                next_projects.push(crate::hive_settings::HiveProject {
                    project_id: uuid::Uuid::new_v4().to_string(),
                    name: crate::hive_settings::default_project_name(&target_path),
                    path: target_path,
                    permissions,
                    max_parallel_subagents: None,
                });
            }
        }
        let removed_project_ids: Vec<_> = existing_projects
            .iter()
            .filter(|project| {
                !next_projects
                    .iter()
                    .any(|next| next.project_id == project.project_id)
            })
            .map(|project| project.project_id.clone())
            .collect();
        settings.projects = next_projects;
        // Explicit removal through the legacy watched-list command still works
        // for paused projects, and never leaves an orphan pause identity.
        let registered_ids: std::collections::BTreeSet<_> = settings
            .projects
            .iter()
            .map(|project| project.project_id.clone())
            .collect();
        settings
            .paused_project_ids
            .retain(|id| registered_ids.contains(id));
        settings.sync_legacy_fields_from_projects();
        if let Err(error) = settings.validate() {
            return serde_json::to_vec(&serde_json::json!({
                "accepted": false,
                "setting_key": "watched_repositories",
                "watched_repositories": previous,
                "error_code": error.to_string(),
            }))
            .map_err(|serialization_error| serialization_error.to_string());
        }
        self.journal
            .save_hive_settings_removing_projects(&settings, &removed_project_ids)
            .await?;
        self.notify_observation_settings_changed();
        let persisted = self.journal.hive_settings().await?;
        let mut hive_state_snapshot = self.snapshot_from_settings(&persisted).await;
        self.attach_core_panel_extensions(&mut hive_state_snapshot)
            .await;
        serde_json::to_vec(&serde_json::json!({
            "accepted": true,
            "setting_key": "watched_repositories",
            "watched_repositories": settings.external_watched_repositories(),
            "hive_state_snapshot": hive_state_snapshot,
            "error_code": "",
        }))
        .map_err(|error| error.to_string())
    }

    /// Validates and persists the isolated provider profile used by Hive.
    pub(crate) async fn save_hive_provider_profile(&self, value: &str) -> Result<Vec<u8>, String> {
        let mut settings = self.journal.hive_settings().await?;
        settings.migrate_legacy_model_settings_for_ipc();
        settings.sync_active_to_provider_config(false);
        let trimmed = value.trim();
        let profile = if trimmed.is_empty() {
            None
        } else {
            Some(trimmed.to_owned())
        };
        settings.select_provider_profile(profile, false);
        if let Err(error) = settings.validate() {
            return serde_json::to_vec(&serde_json::json!({
                "accepted": false,
                "setting_key": "hive_provider_profile",
                "hive_provider_profile": settings.hive_provider_profile,
                "hive_model": settings.hive_model,
                "error_code": error.to_string(),
            }))
            .map_err(|serialization_error| serialization_error.to_string());
        }
        self.journal.save_hive_settings(&settings).await?;
        self.notify_observation_settings_changed();
        serde_json::to_vec(&serde_json::json!({
            "accepted": true,
            "setting_key": "hive_provider_profile",
            "hive_provider_profile": settings.hive_provider_profile,
            "hive_model": settings.hive_model,
            "error_code": "",
        }))
        .map_err(|error| error.to_string())
    }

    /// Validates and persists the isolated model override used by Hive.
    pub(crate) async fn save_hive_model(&self, value: &str) -> Result<Vec<u8>, String> {
        let mut settings = self.journal.hive_settings().await?;
        settings.migrate_legacy_model_settings_for_ipc();
        settings.sync_active_to_provider_config(false);
        let trimmed = value.trim();
        settings.hive_limit_settings_by_model = true;
        let model = if trimmed.is_empty() {
            None
        } else {
            Some(trimmed.to_owned())
        };
        settings.select_active_model(model, false);
        if let Err(error) = settings.validate() {
            return serde_json::to_vec(&serde_json::json!({
                "accepted": false,
                "setting_key": "hive_model",
                "hive_model": settings.hive_model,
                "error_code": error.to_string(),
            }))
            .map_err(|serialization_error| serialization_error.to_string());
        }
        self.journal.save_hive_settings(&settings).await?;
        self.notify_observation_settings_changed();
        serde_json::to_vec(&serde_json::json!({
            "accepted": true,
            "setting_key": "hive_model",
            "hive_model": settings.hive_model,
            "error_code": "",
        }))
        .map_err(|error| error.to_string())
    }

    /// Validates and persists the isolated fallback provider profile used by Hive.
    pub(crate) async fn save_hive_fallback_provider_profile(
        &self,
        value: &str,
    ) -> Result<Vec<u8>, String> {
        let mut settings = self.journal.hive_settings().await?;
        settings.migrate_legacy_model_settings_for_ipc();
        settings.sync_active_to_provider_config(true);
        let trimmed = value.trim();
        let profile = if trimmed.is_empty() {
            None
        } else {
            Some(trimmed.to_owned())
        };
        settings.select_provider_profile(profile, true);
        if let Err(error) = settings.validate() {
            return serde_json::to_vec(&serde_json::json!({
                "accepted": false,
                "setting_key": "hive_fallback_provider_profile",
                "hive_fallback_provider_profile": settings.hive_fallback_provider_profile,
                "hive_fallback_model": settings.hive_fallback_model,
                "error_code": error.to_string(),
            }))
            .map_err(|serialization_error| serialization_error.to_string());
        }
        self.journal.save_hive_settings(&settings).await?;
        serde_json::to_vec(&serde_json::json!({
            "accepted": true,
            "setting_key": "hive_fallback_provider_profile",
            "hive_fallback_provider_profile": settings.hive_fallback_provider_profile,
            "hive_fallback_model": settings.hive_fallback_model,
            "error_code": "",
        }))
        .map_err(|error| error.to_string())
    }

    /// Validates and persists the isolated fallback model override used by Hive.
    pub(crate) async fn save_hive_fallback_model(&self, value: &str) -> Result<Vec<u8>, String> {
        let mut settings = self.journal.hive_settings().await?;
        settings.migrate_legacy_model_settings_for_ipc();
        settings.sync_active_to_provider_config(true);
        let trimmed = value.trim();
        settings.hive_limit_settings_by_model = true;
        let model = if trimmed.is_empty() {
            None
        } else {
            Some(trimmed.to_owned())
        };
        settings.select_active_model(model, true);
        if let Err(error) = settings.validate() {
            return serde_json::to_vec(&serde_json::json!({
                "accepted": false,
                "setting_key": "hive_fallback_model",
                "hive_fallback_model": settings.hive_fallback_model,
                "error_code": error.to_string(),
            }))
            .map_err(|serialization_error| serialization_error.to_string());
        }
        self.journal.save_hive_settings(&settings).await?;
        serde_json::to_vec(&serde_json::json!({
            "accepted": true,
            "setting_key": "hive_fallback_model",
            "hive_fallback_model": settings.hive_fallback_model,
            "error_code": "",
        }))
        .map_err(|error| error.to_string())
    }

    /// Validates and persists the daily background spend ceiling in USD.
    pub(crate) async fn save_daily_budget_usd(&self, value: &str) -> Result<Vec<u8>, String> {
        let mut settings = self.journal.hive_settings().await?;
        let parsed = value.trim().parse::<f64>();
        let valid_value = match parsed {
            Ok(amount)
                if amount.is_finite()
                    && (0.0..=crate::hive_settings::MAX_DAILY_BUDGET_USD).contains(&amount) =>
            {
                Some(amount)
            }
            _ => None,
        };
        let Some(amount) = valid_value else {
            return serde_json::to_vec(&serde_json::json!({
                "accepted": false,
                "daily_budget_usd": settings.daily_budget_usd,
                "error_code": format!(
                    "daily_budget_usd must be a number between 0 and {}",
                    crate::hive_settings::MAX_DAILY_BUDGET_USD
                ),
            }))
            .map_err(|error| error.to_string());
        };
        settings.daily_budget_usd = amount;
        if let Err(error) = settings.validate() {
            return serde_json::to_vec(&serde_json::json!({
                "accepted": false,
                "daily_budget_usd": serde_json::Value::Null,
                "error_code": error.to_string(),
            }))
            .map_err(|serialization_error| serialization_error.to_string());
        }
        self.journal.save_hive_settings(&settings).await?;
        serde_json::to_vec(&serde_json::json!({
            "accepted": true,
            "daily_budget_usd": settings.daily_budget_usd,
            "error_code": "",
        }))
        .map_err(|error| error.to_string())
    }

    /// Validates and persists the proactive evolution toggle.
    pub(crate) async fn save_proactive_evolution_enabled(
        &self,
        value: &str,
        client_role: &str,
    ) -> Result<Vec<u8>, String> {
        let mut settings = self.journal.hive_settings().await?;
        let enabled = match value.trim().to_ascii_lowercase().as_str() {
            "true" | "1" | "yes" | "on" => true,
            "false" | "0" | "no" | "off" => false,
            _ => {
                return serde_json::to_vec(&serde_json::json!({
                    "accepted": false,
                    "setting_key": "proactive_evolution_enabled",
                    "proactive_evolution_enabled": settings.proactive_evolution_enabled,
                    "autonomous_admission_paused": settings.autonomous_admission_paused,
                    "error_code": "proactive_evolution_enabled must be true or false",
                }))
                .map_err(|error| error.to_string());
            }
        };
        let previous_enabled = settings.proactive_evolution_enabled;
        self.journal
            .save_hive_autonomy_legacy_enabled(enabled)
            .await?;
        settings = self.journal.hive_settings().await?;
        if previous_enabled != settings.proactive_evolution_enabled {
            tracing::info!(
                target: "hive.settings",
                client_role = %client_role,
                previous_enabled,
                enabled,
                "proactive_evolution_enabled changed"
            );
        }
        self.notify_observation_settings_changed();
        serde_json::to_vec(&serde_json::json!({
            "accepted": true,
            "setting_key": "proactive_evolution_enabled",
            "proactive_evolution_enabled": settings.proactive_evolution_enabled,
            "autonomous_admission_paused": settings.autonomous_admission_paused,
            "error_code": "",
        }))
        .map_err(|error| error.to_string())
    }

    /// Explicit admission-only control, separate from the legacy cancel switch.
    async fn save_hive_autonomy_mode(
        &self,
        value: &str,
        client_role: &str,
    ) -> Result<Vec<u8>, String> {
        use crate::hive_settings::HiveAutonomyMode;
        let reject = |code: &str| {
            serde_json::to_vec(&serde_json::json!({
                "setting_key": "hive_autonomy_mode", "accepted": false, "error_code": code,
            }))
            .map_err(|error| error.to_string())
        };
        if client_role != "shell" {
            return reject("permission_denied");
        }
        let mode = match value.trim() {
            "run" => HiveAutonomyMode::Run,
            "drain" => HiveAutonomyMode::Drain,
            "stop" => HiveAutonomyMode::Stop,
            _ => return reject("hive_autonomy_invalid_mode"),
        };
        if let Err(error) = self.journal.save_hive_autonomy_mode(mode).await {
            return reject(if error == "hive_autonomy_drain_requires_enabled" {
                "hive_autonomy_drain_requires_enabled"
            } else {
                "hive_autonomy_mode_conflict"
            });
        }
        let settings = self.journal.hive_settings().await?;
        self.notify_observation_settings_changed();
        serde_json::to_vec(&serde_json::json!({
            "setting_key": "hive_autonomy_mode", "accepted": true,
            "proactive_evolution_enabled": settings.proactive_evolution_enabled,
            "autonomous_admission_paused": settings.autonomous_admission_paused,
            "error_code": "",
        }))
        .map_err(|error| error.to_string())
    }

    /// Validates and persists the Hive-wide thinking / reasoning effort level.
    pub(crate) async fn save_hive_reasoning_effort(&self, value: &str) -> Result<Vec<u8>, String> {
        let mut settings = self.journal.hive_settings().await?;
        let normalized = match value.trim().to_ascii_lowercase().as_str() {
            "" | "auto" => None,
            "off" | "none" => Some("off".to_owned()),
            "low" => Some("low".to_owned()),
            "medium" => Some("medium".to_owned()),
            "high" => Some("high".to_owned()),
            "xhigh" => Some("xhigh".to_owned()),
            "max" => Some("max".to_owned()),
            _ => {
                return serde_json::to_vec(&serde_json::json!({
                    "accepted": false,
                    "setting_key": "hive_reasoning_effort",
                    "hive_reasoning_effort": settings.hive_reasoning_effort,
                    "error_code": "hive_reasoning_effort must be auto, off, low, medium, high, xhigh, or max",
                }))
                .map_err(|error| error.to_string());
            }
        };
        settings.hive_reasoning_effort = normalized;
        self.journal.save_hive_settings(&settings).await?;
        self.notify_observation_settings_changed();
        serde_json::to_vec(&serde_json::json!({
            "accepted": true,
            "setting_key": "hive_reasoning_effort",
            "hive_reasoning_effort": settings.hive_reasoning_effort,
            "error_code": "",
        }))
        .map_err(|error| error.to_string())
    }

    /// Validates and persists a Hive-wide context limit setting (`hive_max_context_tokens` or `hive_context_compression_tokens`).
    pub(crate) async fn save_hive_context_tokens_setting(
        &self,
        key: &str,
        value: &str,
    ) -> Result<Vec<u8>, String> {
        let mut settings = self.journal.hive_settings().await?;
        let trimmed = value.trim();
        let parsed = if trimmed.is_empty() || trimmed == "0" {
            None
        } else {
            match trimmed.parse::<u32>() {
                Ok(tokens) if tokens <= 1_000_000_000 => Some(tokens),
                _ => {
                    let current = if key == "hive_max_context_tokens" {
                        settings.hive_max_context_tokens
                    } else {
                        settings.hive_context_compression_tokens
                    };
                    return serde_json::to_vec(&serde_json::json!({
                        "accepted": false,
                        "setting_key": key,
                        key: current,
                        "error_code": "context token limit must be a non-negative integer up to 1000000000",
                    }))
                    .map_err(|error| error.to_string());
                }
            }
        };
        if key == "hive_max_context_tokens" {
            settings.hive_max_context_tokens = parsed;
        } else {
            settings.hive_context_compression_tokens = parsed;
        }
        self.journal.save_hive_settings(&settings).await?;
        self.notify_observation_settings_changed();
        serde_json::to_vec(&serde_json::json!({
            "accepted": true,
            "setting_key": key,
            key: parsed,
            "error_code": "",
        }))
        .map_err(|error| error.to_string())
    }

    async fn save_hive_request_limits_batch(&self, value: &str) -> Result<Vec<u8>, String> {
        let key = "hive_request_limits";
        let Ok(update) = serde_json::from_str::<HiveRequestLimitsUpdate>(value) else {
            return self.hive_limit_rejected(key, "invalid request limits payload");
        };
        let mut settings = self.journal.hive_settings().await?;
        settings.migrate_legacy_model_settings_for_ipc();
        settings.hive_limit_settings_by_model = true;
        if let Some(interval) = update.hive_request_interval_ms {
            settings.hive_request_interval_ms = interval;
        }
        let active_primary_key = crate::hive_settings::HiveSettings::normalize_provider_config_key(
            settings.hive_provider_profile.as_deref(),
            false,
        )
        .unwrap_or_else(|| "rout".to_owned());
        let target_primary_key = crate::hive_settings::HiveSettings::normalize_provider_config_key(
            update.primary_profile.as_deref(),
            false,
        )
        .unwrap_or_else(|| active_primary_key.clone());
        let primary_route_is_active =
            update.primary_profile.is_none() || target_primary_key == active_primary_key;
        let primary_model = update
            .primary_model
            .as_deref()
            .map(str::trim)
            .filter(|model| !model.is_empty())
            .map(str::to_owned);
        let primary_model_provided =
            update.primary_model_provided || update.primary_model.is_some();
        let primary_reset_schedule = update.primary_reset_schedule.unwrap_or(
            evohime_model_gateway::config::LimitResetSchedule {
                enabled: update.primary_quota_reset_utc_midnight,
                time_minutes: 0,
                utc_offset_hours: 0,
            },
        );
        let primary_quota_reset_utc_midnight =
            update.primary_quota_reset_utc_midnight || primary_reset_schedule.enabled;
        let primary_token_quota_configured = update.primary_token_quota > 0;

        let mut primary_entry = settings
            .hive_provider_configs
            .get(&target_primary_key)
            .cloned()
            .unwrap_or_else(|| {
                if target_primary_key == active_primary_key {
                    settings.active_provider_config(false)
                } else {
                    crate::hive_settings::HiveProviderRouteSettings::default()
                }
            });
        let primary_selected_model = if primary_model_provided {
            primary_model.clone()
        } else {
            primary_entry.model.clone().or_else(|| {
                primary_route_is_active
                    .then(|| settings.hive_model.clone())
                    .flatten()
            })
        };
        if primary_model_provided || primary_entry.model.is_none() {
            primary_entry.model = primary_selected_model.clone();
        }
        let primary_model_settings = crate::hive_settings::HiveProviderModelSettings {
            limits: update.primary_limits,
            daily_token_quota: update.primary_token_quota,
            quota_reset_utc_midnight: primary_quota_reset_utc_midnight,
            reset_schedule: primary_reset_schedule,
            token_quota_configured: primary_token_quota_configured,
        };
        if let Some(model) = primary_selected_model.as_deref() {
            if primary_model_provided {
                primary_entry
                    .model_settings
                    .insert(model.to_owned(), primary_model_settings);
            } else {
                primary_entry.save_model_settings(model, primary_model_settings);
            }
        } else {
            primary_entry.limits = primary_model_settings.limits;
            primary_entry.daily_token_quota = primary_model_settings.daily_token_quota;
            primary_entry.quota_reset_utc_midnight =
                primary_model_settings.quota_reset_utc_midnight;
            primary_entry.reset_schedule = primary_model_settings.reset_schedule;
            primary_entry.token_quota_configured = primary_model_settings.token_quota_configured;
        }
        if let Some(weights) = update.primary_model_token_weights {
            primary_entry.model_token_weights = weights;
        }
        settings
            .hive_provider_configs
            .insert(target_primary_key.clone(), primary_entry.clone());
        if primary_route_is_active {
            if update.primary_profile.is_some() {
                settings.hive_provider_profile = Some(target_primary_key.clone());
            }
            if primary_model_provided {
                settings.hive_model = primary_model.clone();
            }
            settings.set_active_provider_config(primary_entry, false);
            settings.apply_active_model_settings(false);
        }

        let active_fallback_key = crate::hive_settings::HiveSettings::normalize_provider_config_key(
            settings.hive_fallback_provider_profile.as_deref(),
            true,
        );
        let target_fallback_key = update
            .fallback_profile
            .as_deref()
            .and_then(|p| {
                crate::hive_settings::HiveSettings::normalize_provider_config_key(Some(p), true)
            })
            .or_else(|| active_fallback_key.clone());
        let fallback_route_is_active =
            update.fallback_profile.is_none() || target_fallback_key == active_fallback_key;
        let fallback_model = update
            .fallback_model
            .as_deref()
            .map(str::trim)
            .filter(|model| !model.is_empty())
            .map(str::to_owned);
        let fallback_model_provided =
            update.fallback_model_provided || update.fallback_model.is_some();
        let fallback_reset_schedule = update.fallback_reset_schedule.unwrap_or(
            evohime_model_gateway::config::LimitResetSchedule {
                enabled: update.fallback_quota_reset_utc_midnight,
                time_minutes: 0,
                utc_offset_hours: 0,
            },
        );
        let fallback_quota_reset_utc_midnight =
            update.fallback_quota_reset_utc_midnight || fallback_reset_schedule.enabled;
        let fallback_token_quota_configured = update.fallback_token_quota > 0;
        if let Some(ref fb_key) = target_fallback_key {
            let mut fb_entry = settings
                .hive_fallback_provider_configs
                .get(fb_key)
                .cloned()
                .unwrap_or_else(|| {
                    if Some(fb_key) == active_fallback_key.as_ref() {
                        settings.active_provider_config(true)
                    } else {
                        crate::hive_settings::HiveProviderRouteSettings::default()
                    }
                });
            let fallback_selected_model = if fallback_model_provided {
                fallback_model.clone()
            } else {
                fb_entry.model.clone().or_else(|| {
                    fallback_route_is_active
                        .then(|| settings.hive_fallback_model.clone())
                        .flatten()
                })
            };
            if fallback_model_provided || fb_entry.model.is_none() {
                fb_entry.model = fallback_selected_model.clone();
            }
            let fallback_model_settings = crate::hive_settings::HiveProviderModelSettings {
                limits: update.fallback_limits,
                daily_token_quota: update.fallback_token_quota,
                quota_reset_utc_midnight: fallback_quota_reset_utc_midnight,
                reset_schedule: fallback_reset_schedule,
                token_quota_configured: fallback_token_quota_configured,
            };
            if let Some(model) = fallback_selected_model.as_deref() {
                if fallback_model_provided {
                    fb_entry
                        .model_settings
                        .insert(model.to_owned(), fallback_model_settings);
                } else {
                    fb_entry.save_model_settings(model, fallback_model_settings);
                }
            } else {
                fb_entry.limits = fallback_model_settings.limits;
                fb_entry.daily_token_quota = fallback_model_settings.daily_token_quota;
                fb_entry.quota_reset_utc_midnight =
                    fallback_model_settings.quota_reset_utc_midnight;
                fb_entry.reset_schedule = fallback_model_settings.reset_schedule;
                fb_entry.token_quota_configured = fallback_model_settings.token_quota_configured;
            }
            if let Some(weights) = update.fallback_model_token_weights {
                fb_entry.model_token_weights = weights;
            }
            settings
                .hive_fallback_provider_configs
                .insert(fb_key.clone(), fb_entry);
        }
        if fallback_route_is_active {
            if let Some(fb_key) = target_fallback_key.as_deref() {
                if let Some(entry) = settings.hive_fallback_provider_configs.get(fb_key).cloned() {
                    if fallback_model_provided {
                        settings.hive_fallback_model = fallback_model.clone();
                    }
                    settings.set_active_provider_config(entry, true);
                    settings.apply_active_model_settings(true);
                }
            } else {
                if fallback_model_provided {
                    settings.hive_fallback_model = fallback_model.clone();
                }
                settings.hive_fallback_provider_limits = update.fallback_limits;
                settings.hive_fallback_daily_token_quota = update.fallback_token_quota;
                settings.hive_fallback_quota_reset_utc_midnight = fallback_quota_reset_utc_midnight;
                settings.hive_fallback_reset_schedule = fallback_reset_schedule;
                settings.hive_fallback_token_quota_configured = fallback_token_quota_configured;
            }
        }
        if let Err(error) = settings.validate() {
            return self.hive_limit_rejected(key, &error.to_string());
        }
        self.journal.save_hive_settings(&settings).await?;
        self.notify_observation_settings_changed();
        serde_json::to_vec(&serde_json::json!({
            "accepted": true, "setting_key": key, "error_code": ""
        }))
        .map_err(|error| error.to_string())
    }

    async fn save_hive_request_limits(&self, key: &str, value: &str) -> Result<Vec<u8>, String> {
        let mut settings = self.journal.hive_settings().await?;
        settings.migrate_legacy_model_settings_for_ipc();
        settings.hive_limit_settings_by_model = true;
        let parsed = serde_json::from_str::<evohime_model_gateway::ProviderLimits>(value);
        let Ok(limits) = parsed else {
            return self
                .hive_limit_rejected(key, "request limits must contain rpm, rph, rp4h and rpd");
        };
        let (setting_key, output_key) = if key == "hive_provider_limits" {
            settings.hive_provider_limits = limits;
            settings.save_active_model_limits(false);
            (key, "hive_provider_limits")
        } else {
            settings.hive_fallback_provider_limits = limits;
            settings.save_active_model_limits(true);
            (key, "hive_fallback_provider_limits")
        };
        self.journal.save_hive_settings(&settings).await?;
        serde_json::to_vec(&serde_json::json!({
            "accepted": true,
            "setting_key": setting_key,
            output_key: limits,
            "error_code": ""
        }))
        .map_err(|error| error.to_string())
    }

    async fn save_hive_token_quota(&self, key: &str, value: &str) -> Result<Vec<u8>, String> {
        let mut settings = self.journal.hive_settings().await?;
        settings.migrate_legacy_model_settings_for_ipc();
        settings.hive_limit_settings_by_model = true;
        let quota = value
            .trim()
            .parse::<u64>()
            .ok()
            .filter(|quota| *quota <= 1_000_000_000_000);
        let Some(quota) = quota else {
            return self
                .hive_limit_rejected(key, "daily token quota must be between 0 and 1000000000000");
        };
        let (setting_key, configured_key, output_key) = if key == "hive_daily_token_quota" {
            settings.hive_daily_token_quota = quota;
            settings.hive_token_quota_configured = quota > 0;
            (key, "hive_token_quota_configured", "hive_daily_token_quota")
        } else {
            settings.hive_fallback_daily_token_quota = quota;
            settings.hive_fallback_token_quota_configured = quota > 0;
            (
                key,
                "hive_fallback_token_quota_configured",
                "hive_fallback_daily_token_quota",
            )
        };
        settings.save_active_model_limits(key == "hive_fallback_daily_token_quota");
        self.journal.save_hive_settings(&settings).await?;
        serde_json::to_vec(&serde_json::json!({
            "accepted": true,
            "setting_key": setting_key,
            output_key: quota,
            configured_key: quota > 0,
            "error_code": ""
        }))
        .map_err(|error| error.to_string())
    }

    async fn save_hive_quota_reset(&self, key: &str, value: &str) -> Result<Vec<u8>, String> {
        let mut settings = self.journal.hive_settings().await?;
        settings.migrate_legacy_model_settings_for_ipc();
        settings.hive_limit_settings_by_model = true;
        let reset = match value.trim() {
            "true" | "1" => true,
            "false" | "0" => false,
            _ => return self.hive_limit_rejected(key, "quota reset flag must be true or false"),
        };
        let (setting_key, output_key) = if key == "hive_quota_reset_utc_midnight" {
            settings.hive_quota_reset_utc_midnight = reset;
            (key, "hive_quota_reset_utc_midnight")
        } else {
            settings.hive_fallback_quota_reset_utc_midnight = reset;
            (key, "hive_fallback_quota_reset_utc_midnight")
        };
        settings.save_active_model_limits(key == "hive_fallback_quota_reset_utc_midnight");
        self.journal.save_hive_settings(&settings).await?;
        serde_json::to_vec(&serde_json::json!({
            "accepted": true,
            "setting_key": setting_key,
            output_key: reset,
            "error_code": ""
        }))
        .map_err(|error| error.to_string())
    }

    fn hive_limit_rejected(&self, key: &str, error: &str) -> Result<Vec<u8>, String> {
        serde_json::to_vec(&serde_json::json!({
            "accepted": false,
            "setting_key": key,
            "error_code": error
        }))
        .map_err(|serialization_error| serialization_error.to_string())
    }

    pub(super) fn notify_observation_settings_changed(&self) {
        if let Some(proxy) = self.pulse.as_ref() {
            let proxy = std::sync::Arc::clone(proxy);
            tokio::spawn(async move {
                if let Err(error) = proxy.notify_settings_changed().await {
                    tracing::debug!(
                        error = %error,
                        "failed to notify external hive daemon of settings change"
                    );
                }
            });
        }
    }

    /// Validates and persists a full HiveSettings document (used by the Hive
    /// daemon to persist migrated settings on startup).
    pub(crate) async fn save_hive_settings_payload(&self, value: &str) -> Result<Vec<u8>, String> {
        match self.journal.save_hive_settings_payload(value).await {
            Ok(_) => serde_json::to_vec(&serde_json::json!({
                "accepted": true,
                "setting_key": "hive_settings",
                "error_code": "",
            }))
            .map_err(|error| error.to_string()),
            Err(error) => serde_json::to_vec(&serde_json::json!({
                "accepted": false,
                "setting_key": "hive_settings",
                "error_code": error,
            }))
            .map_err(|serialization_error| serialization_error.to_string()),
        }
    }

    async fn save_observation_interval_secs(
        &self,
        key: &str,
        value: &str,
    ) -> Result<Vec<u8>, String> {
        let mut settings = self.journal.hive_settings().await?;
        let Ok(secs) = value.trim().parse::<u64>() else {
            return self.hive_limit_rejected(key, "interval must be a positive integer");
        };
        if key == "local_observation_interval_secs" {
            settings.local_observation_interval_secs = secs;
        } else {
            settings.llm_dispatch_interval_secs = secs;
        }
        if let Err(error) = settings.validate() {
            return self.hive_limit_rejected(key, &error.to_string());
        }
        self.journal.save_hive_settings(&settings).await?;
        self.notify_observation_settings_changed();
        serde_json::to_vec(&serde_json::json!({
            "accepted": true,
            "setting_key": key,
            key: secs,
            "error_code": "",
        }))
        .map_err(|error| error.to_string())
    }

    /// Authenticated Shell mutation of one registered project override, with exact field presence.
    async fn save_project_max_parallel_subagents(
        &self,
        value: &str,
        client_role: &str,
    ) -> Result<Vec<u8>, String> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Selection {
            project_id: String,
            // Value (not Option) requires the field to be present; null explicitly inherits.
            max_parallel_subagents: serde_json::Value,
        }
        let key = "project_max_parallel_subagents";
        let reject = |code: &str| {
            serde_json::to_vec(&serde_json::json!({
                "accepted": false, "setting_key": key, "error_code": code,
            }))
            .map_err(|error| error.to_string())
        };
        if client_role != "shell" {
            return reject("permission_denied");
        }
        if value.len() > 1024 {
            return reject("hive_project_parallel_invalid");
        }
        let Ok(selection) = serde_json::from_str::<Selection>(value) else {
            return reject("hive_project_parallel_invalid");
        };
        let project_id = selection.project_id;
        if project_id.is_empty() || project_id.len() > 128 || project_id.trim() != project_id {
            return reject("hive_project_parallel_invalid");
        }
        let max_parallel_subagents = if selection.max_parallel_subagents.is_null() {
            None
        } else if let Some(number) = selection
            .max_parallel_subagents
            .as_u64()
            .filter(|n| *n <= crate::hive_settings::MAX_SUBAGENT_HARD_LIMIT as u64)
        {
            Some(number as u32)
        } else {
            return reject("hive_project_parallel_invalid");
        };
        if self
            .journal
            .hive_settings()
            .await?
            .project_by_id(&project_id)
            .is_none()
        {
            return reject("hive_project_parallel_unknown");
        }
        let Ok(revision) = self
            .journal
            .set_hive_project_max_parallel_subagents(&project_id, max_parallel_subagents)
            .await
        else {
            return reject("hive_project_parallel_conflict");
        };
        serde_json::to_vec(&serde_json::json!({
            "accepted": true, "setting_key": key, "project_id": project_id,
            "max_parallel_subagents": max_parallel_subagents, "revision": revision,
            "error_code": "",
        }))
        .map_err(|error| error.to_string())
    }

    async fn save_max_parallel_subagents(&self, value: &str) -> Result<Vec<u8>, String> {
        let key = "max_parallel_subagents";
        let Ok(parsed) = value.trim().parse::<u32>() else {
            return serde_json::to_vec(&serde_json::json!({
                "accepted": false,
                "setting_key": key,
                "error_code": "Максимум агентов должен быть целым числом от 0 до 4294967295.",
            }))
            .map_err(|error| error.to_string());
        };
        let mut settings = self.journal.hive_settings().await?;
        settings.max_parallel_subagents = parsed;
        if let Err(error) = settings.validate() {
            return serde_json::to_vec(&serde_json::json!({
                "accepted": false,
                "setting_key": key,
                "error_code": error.to_string(),
            }))
            .map_err(|error| error.to_string());
        }
        self.journal.save_hive_settings(&settings).await?;
        serde_json::to_vec(&serde_json::json!({
            "accepted": true,
            "setting_key": key,
            key: parsed,
            "error_code": "",
        }))
        .map_err(|error| error.to_string())
    }

    /// Явный выбор исполнителя только из авторизованной оболочки.
    async fn save_hive_backend(&self, value: &str, client_role: &str) -> Result<Vec<u8>, String> {
        use crate::hive_settings::HiveExecutionBackend;
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Selection {
            backend: HiveExecutionBackend,
            #[serde(default)]
            model: Option<String>,
            #[serde(default)]
            reasoning_effort: Option<String>,
        }
        let reject = |code: &str| {
            serde_json::to_vec(&serde_json::json!({
                "setting_key": "hive_execution_backend", "accepted": false, "error_code": code,
            }))
            .map_err(|error| error.to_string())
        };
        if client_role != "shell" {
            return reject("permission_denied");
        }
        let Ok(selection) = serde_json::from_str::<Selection>(value) else {
            return reject("hive_codex_invalid_selection");
        };
        if selection.backend == HiveExecutionBackend::CodexCli {
            let Some(model) = selection.model.as_deref().filter(|model| {
                !model.is_empty()
                    && model.len() <= 128
                    && model
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_' || b == b'.')
            }) else {
                return reject("hive_codex_model_missing");
            };
            let Some(effort) = selection.reasoning_effort.as_deref().filter(|effort| {
                !effort.is_empty()
                    && effort.len() <= 32
                    && effort
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
            }) else {
                return reject("hive_codex_invalid_effort");
            };
            let validated = tokio::time::timeout(std::time::Duration::from_secs(30), async {
                let process = crate::hive_codex_process::owner().await?;
                process.validate_selection(model, Some(effort)).await?;
                crate::hive_codex_session::probe_isolation(&process, model)
                    .await
                    .map_err(|_| crate::hive_codex_protocol::ProtocolError::Rejected)
            })
            .await;
            if !matches!(validated, Ok(Ok(()))) {
                return reject("hive_codex_selection_unavailable");
            }
        }
        if self
            .journal
            .save_hive_backend_selection(
                selection.backend,
                selection.model,
                selection.reasoning_effort,
            )
            .await
            .is_err()
        {
            return reject("hive_codex_settings_conflict");
        }
        let settings = self.journal.hive_settings().await?;
        serde_json::to_vec(&serde_json::json!({
            "setting_key": "hive_execution_backend", "accepted": true,
            "hive_execution_backend": settings.hive_execution_backend,
            "hive_codex_model": settings.hive_codex_model,
            "hive_codex_reasoning_effort": settings.hive_codex_reasoning_effort,
        }))
        .map_err(|error| error.to_string())
    }

    /// Updates a named HiveSettings entry in Core durable storage.
    pub(crate) async fn set_hive_setting(
        &self,
        key: &str,
        value: &str,
        client_role: &str,
    ) -> Result<Vec<u8>, String> {
        let normalized_key = key.trim();
        let response = match normalized_key {
            "watched_repositories" => self.save_watched_repositories(value).await,
            "project_permissions" => self.save_project_permissions(value).await,
            "hive_execution_backend" => self.save_hive_backend(value, client_role).await,
            "hive_provider_profile" => self.save_hive_provider_profile(value).await,
            "hive_model" => self.save_hive_model(value).await,
            "hive_fallback_provider_profile" => {
                self.save_hive_fallback_provider_profile(value).await
            }
            "hive_fallback_model" => self.save_hive_fallback_model(value).await,
            "daily_budget_usd" => self.save_daily_budget_usd(value).await,
            "local_observation_interval_secs" | "llm_dispatch_interval_secs" => {
                self.save_observation_interval_secs(normalized_key, value)
                    .await
            }
            "hive_request_limits" => self.save_hive_request_limits_batch(value).await,
            "hive_provider_limits" | "hive_fallback_provider_limits" => {
                self.save_hive_request_limits(key, value).await
            }
            "hive_daily_token_quota" | "hive_fallback_daily_token_quota" => {
                self.save_hive_token_quota(key, value).await
            }
            "hive_quota_reset_utc_midnight" | "hive_fallback_quota_reset_utc_midnight" => {
                self.save_hive_quota_reset(key, value).await
            }
            "proactive_evolution_enabled" => {
                self.save_proactive_evolution_enabled(value, client_role)
                    .await
            }
            "hive_autonomy_mode" => self.save_hive_autonomy_mode(value, client_role).await,
            "hive_reasoning_effort" => self.save_hive_reasoning_effort(value).await,
            "hive_max_context_tokens" | "hive_context_compression_tokens" => {
                self.save_hive_context_tokens_setting(key, value).await
            }
            "max_parallel_subagents" => self.save_max_parallel_subagents(value).await,
            "project_max_parallel_subagents" => {
                self.save_project_max_parallel_subagents(value, client_role)
                    .await
            }
            "hive_settings" => self.save_hive_settings_payload(value).await,
            other => serde_json::to_vec(&serde_json::json!({
                "accepted": false,
                "error_code": format!("unknown hive setting: {other}"),
            }))
            .map_err(|error| error.to_string()),
        }?;
        let updates_hive_gateway = matches!(
            normalized_key,
            "hive_provider_profile"
                | "hive_model"
                | "hive_fallback_provider_profile"
                | "hive_fallback_model"
                | "hive_request_limits"
                | "hive_provider_limits"
                | "hive_fallback_provider_limits"
                | "hive_daily_token_quota"
                | "hive_fallback_daily_token_quota"
                | "hive_quota_reset_utc_midnight"
                | "hive_fallback_quota_reset_utc_midnight"
                | "hive_settings"
        );
        if updates_hive_gateway
            && serde_json::from_slice::<serde_json::Value>(&response)
                .ok()
                .and_then(|parsed| parsed.get("accepted").and_then(serde_json::Value::as_bool))
                .unwrap_or(false)
        {
            if let Ok(settings) = self.journal.hive_settings().await {
                self.refresh_hive_gateway_routes(&settings).await;
            }
        }
        self.notify_observation_settings_changed();
        Ok(response)
    }

    /// Persists explicit permission overrides for validated Hive projects.
    pub(crate) async fn save_project_permissions(&self, value: &str) -> Result<Vec<u8>, String> {
        let mut settings = self.journal.hive_settings().await?;
        let parsed: std::collections::BTreeMap<
            String,
            crate::hive_settings::HiveProjectPermissions,
        > = match serde_json::from_str(value) {
            Ok(parsed) => parsed,
            Err(error) => {
                return serde_json::to_vec(&serde_json::json!({
                    "accepted": false,
                    "setting_key": "project_permissions",
                    "error_code": format!("invalid project permissions: {error}"),
                }))
                .map_err(|error| error.to_string());
            }
        };
        if parsed.len() > 256 {
            return serde_json::to_vec(&serde_json::json!({
                "accepted": false,
                "setting_key": "project_permissions",
                "error_code": "Слишком много проектов.",
            }))
            .map_err(|error| error.to_string());
        }
        for path in parsed.keys() {
            let is_registered = settings
                .all_workspace_paths()
                .iter()
                .any(|project| crate::hive_settings::paths_refer_to_same_repo(project, path));
            if path.len() > 4_096 || !std::path::Path::new(path).is_absolute() || !is_registered {
                return serde_json::to_vec(&serde_json::json!({
                    "accepted": false,
                    "setting_key": "project_permissions",
                    "error_code": "Разрешения можно задать только для добавленного проекта.",
                }))
                .map_err(|error| error.to_string());
            }
        }
        for (path, perms) in &parsed {
            if let Some(project) = settings
                .projects
                .iter_mut()
                .find(|project| crate::hive_settings::paths_refer_to_same_repo(&project.path, path))
            {
                project.permissions = *perms;
            }
        }
        settings.project_permissions = parsed;
        self.journal.save_hive_settings(&settings).await?;
        serde_json::to_vec(&serde_json::json!({
            "accepted": true,
            "setting_key": "project_permissions",
            "project_permissions": settings.project_permissions,
            "error_code": "",
        }))
        .map_err(|error| error.to_string())
    }

    /// Builds the read-only hive snapshot from the durable child projection
    /// window and the validated hive settings.
    ///
    /// A failed settings read must not replace the last known project list.
    pub(super) async fn hive_state_snapshot(
        &self,
    ) -> Result<crate::hive_state::HiveStateSnapshot, String> {
        self.hive_state_snapshot_with_options(false).await
    }

    /// Same as [`Self::hive_state_snapshot`], but `skip_daemon_proxy` serves
    /// the journal-built snapshot directly. Requests answered back to the
    /// Hive daemon must use it: proxying into the daemon re-enters its only
    /// serialized Core session and deadlocks the chain.
    pub(super) async fn hive_state_snapshot_with_options(
        &self,
        skip_daemon_proxy: bool,
    ) -> Result<crate::hive_state::HiveStateSnapshot, String> {
        if !skip_daemon_proxy {
            if let Some(proxy) = self.pulse.as_ref() {
                if let Ok(mut snapshot) = proxy.hive_state_snapshot().await {
                    // A mixed-version daemon or stale projection must not report
                    // old scheduling participation after a durable pause/resume.
                    let settings = self.journal.hive_settings().await?;
                    if snapshot.hive_execution_backend == settings.hive_execution_backend
                        && snapshot.hive_codex_model == settings.hive_codex_model
                        && snapshot.hive_codex_reasoning_effort
                            == settings.hive_codex_reasoning_effort
                        && snapshot.projects.len() == settings.projects().len()
                        && snapshot.projects.iter().all(|project| {
                            settings
                                .project_by_id(&project.project_id)
                                .is_some_and(|registered| {
                                    crate::hive_settings::paths_refer_to_same_repo(
                                        &registered.path,
                                        &project.path,
                                    )
                                })
                        })
                    {
                        snapshot.proactive_evolution_enabled = settings.proactive_evolution_enabled;
                        snapshot.autonomous_admission_paused = settings.autonomous_admission_paused;
                        snapshot.limits.max_parallel_subagents = settings.max_parallel_subagents;
                        snapshot.limits.max_subagents_per_worker =
                            settings.effective_worker_ceiling() as u16;
                        set_core_batch_limit(&mut snapshot.limits, &settings);
                        for project in &mut snapshot.projects {
                            project.paused = settings.is_project_paused(&project.project_id);
                            project.max_parallel_subagents = settings
                                .project_by_id(&project.project_id)
                                .and_then(|registered| registered.max_parallel_subagents);
                            project.direct_batch_ceiling =
                                Some(core_direct_batch_ceiling(&settings, &project.project_id));
                        }
                        self.attach_core_panel_extensions(&mut snapshot).await;
                        return Ok(snapshot);
                    }
                    let mut snapshot = self.snapshot_from_settings(&settings).await;
                    self.attach_core_panel_extensions(&mut snapshot).await;
                    return Ok(snapshot);
                }
            }
        }
        let settings = self.journal.hive_settings().await?;
        let mut snapshot = self.snapshot_from_settings(&settings).await;
        self.attach_core_panel_extensions(&mut snapshot).await;
        Ok(snapshot)
    }

    async fn attach_core_panel_extensions(
        &self,
        snapshot: &mut crate::hive_state::HiveStateSnapshot,
    ) {
        snapshot.execution_queues.clear();
        for project in &snapshot.projects {
            // The bounded event/assignment history is not a complete queue census,
            // and the queue source has no comparable per-assignment priority.
            snapshot.execution_queues.insert(
                project.project_id.clone(),
                crate::hive_state::HiveProjectExecutionQueue::unavailable(),
            );
        }
        let Some(coordinator) = self.coordinator.as_ref() else {
            snapshot.host_resources = None;
            return;
        };
        let Some(host) = coordinator.latest_host_resource_snapshot().await else {
            snapshot.host_resources = None;
            return;
        };
        let now_ms = chrono::Utc::now().timestamp_millis();
        let metric = |value: &crate::host_resource_telemetry::MeasuredMetric| {
            let max_age_ms = crate::host_resource_telemetry::PressurePolicy::default()
                .max_age_ms
                .min(value.freshness_ms);
            let current = value.status == crate::host_resource_telemetry::MetricStatus::Available
                && now_ms >= value.observed_at_ms
                && (now_ms - value.observed_at_ms) as u64 <= max_age_ms;
            let status = match value.status {
                crate::host_resource_telemetry::MetricStatus::Available if current => "available",
                crate::host_resource_telemetry::MetricStatus::Available
                | crate::host_resource_telemetry::MetricStatus::Stale => "stale",
                crate::host_resource_telemetry::MetricStatus::Unavailable => "unavailable",
                crate::host_resource_telemetry::MetricStatus::PermissionDenied => {
                    "permission_denied"
                }
                crate::host_resource_telemetry::MetricStatus::Unsupported => "unsupported",
                crate::host_resource_telemetry::MetricStatus::TransientFailure => {
                    "transient_failure"
                }
                crate::host_resource_telemetry::MetricStatus::InvalidSample => "invalid_sample",
                crate::host_resource_telemetry::MetricStatus::NotCollected => "not_collected",
            };
            crate::hive_state::HiveHostMetric {
                value: value.value.filter(|_| current),
                unit: value.unit.clone(),
                source: value.source.clone(),
                observed_at_ms: value.observed_at_ms,
                freshness_ms: value.freshness_ms,
                status: status.into(),
            }
        };
        snapshot.host_resources = Some(crate::hive_state::HiveHostResources {
            observed_at_ms: host.observed_at_ms,
            cpu_percent: metric(&host.cpu_percent),
            memory_available_percent: metric(&host.memory_available_percent),
            memory_total_bytes: metric(&host.memory_total_bytes),
            memory_available_bytes: metric(&host.memory_available_bytes),
            storage_free_percent: metric(&host.storage_free_percent),
            storage_total_bytes: metric(&host.storage_total_bytes),
            storage_available_bytes: metric(&host.storage_available_bytes),
            storage_volume: host.storage_volume,
            gpu_percent: None,
        });
    }

    async fn snapshot_from_settings(
        &self,
        settings: &crate::hive_settings::HiveSettings,
    ) -> crate::hive_state::HiveStateSnapshot {
        use evohime_hive_contract::HiveJournalProvider as _;

        let mut active_by_project: std::collections::HashMap<
            String,
            std::collections::HashSet<String>,
        > = std::collections::HashMap::new();
        let mut active_agents_map: std::collections::HashMap<
            String,
            crate::hive_state::HiveActiveAgent,
        > = std::collections::HashMap::new();
        let mut attention_by_project: std::collections::HashMap<
            String,
            std::collections::HashSet<String>,
        > = std::collections::HashMap::new();
        let mut tasks_by_project: std::collections::HashMap<
            String,
            std::collections::HashSet<String>,
        > = std::collections::HashMap::new();
        if let Ok(events) = self
            .journal
            .replay_recent_events_by_types(evohime_hive_contract::HIVE_PROJECTION_EVENT_TYPES, 512)
            .await
        {
            for event in events {
                if event.event_type != "child.workflow" {
                    let terminal_state = matches!(
                        event.event_type.as_str(),
                        "task.completed" | "task.failed" | "task.stopped"
                    );
                    if terminal_state && !event.task_id.trim().is_empty() {
                        active_agents_map
                            .retain(|id, _| !hive_task_is_same_or_child(id, &event.task_id));
                        for active in active_by_project.values_mut() {
                            active.retain(|id| !hive_task_is_same_or_child(id, &event.task_id));
                        }
                    }
                    continue;
                }
                let Ok(val) = serde_json::from_slice::<serde_json::Value>(&event.payload) else {
                    continue;
                };
                let Some(project_id) = val
                    .get("project_id")
                    .and_then(serde_json::Value::as_str)
                    .map(str::to_owned)
                else {
                    continue;
                };
                let Some(child_id) = val
                    .get("child_task_id")
                    .and_then(serde_json::Value::as_str)
                    .map(str::to_owned)
                else {
                    continue;
                };
                let parent_id = val
                    .get("parent_task_id")
                    .and_then(serde_json::Value::as_str)
                    .unwrap_or(event.task_id.as_str())
                    .to_owned();
                tasks_by_project
                    .entry(project_id.clone())
                    .or_default()
                    .insert(parent_id);
                let state = val
                    .get("state")
                    .and_then(serde_json::Value::as_str)
                    .unwrap_or_default();
                if state == "running" {
                    let role = val
                        .get("role")
                        .and_then(serde_json::Value::as_str)
                        .unwrap_or("worker")
                        .to_owned();
                    let display_name = val
                        .get("display_name")
                        .and_then(serde_json::Value::as_str)
                        .map(str::to_owned);
                    let depth = val
                        .get("depth")
                        .and_then(serde_json::Value::as_u64)
                        .unwrap_or(1) as u8;
                    let spawned_subagents = val
                        .get("spawned_subagents")
                        .and_then(serde_json::Value::as_u64)
                        .unwrap_or(0)
                        .min(u16::MAX as u64) as u16;
                    let ceiling = val
                        .get("planned_ceiling")
                        .and_then(serde_json::Value::as_u64)
                        .unwrap_or(1)
                        .min(u16::MAX as u64) as u16;
                    active_agents_map.insert(
                        child_id.clone(),
                        crate::hive_state::HiveActiveAgent {
                            id: child_id.clone(),
                            display_name,
                            role,
                            current_action: "running".into(),
                            depth,
                            spawned_subagents,
                            ceiling,
                            session: None,
                            project_id: Some(project_id.clone()),
                        },
                    );
                    active_by_project
                        .entry(project_id.clone())
                        .or_default()
                        .insert(child_id.clone());
                    attention_by_project
                        .entry(project_id)
                        .or_default()
                        .remove(&child_id);
                } else {
                    active_agents_map.remove(&child_id);
                    if let Some(active) = active_by_project.get_mut(&project_id) {
                        active.remove(&child_id);
                    }
                    if matches!(state, "failed" | "rejected" | "timed_out") {
                        attention_by_project
                            .entry(project_id)
                            .or_default()
                            .insert(child_id);
                    } else if let Some(attn) = attention_by_project.get_mut(&project_id) {
                        attn.remove(&child_id);
                    }
                }
            }
        }
        let mut active_agents: Vec<crate::hive_state::HiveActiveAgent> =
            active_agents_map.into_values().take(64).collect();
        active_agents.sort_by(|left, right| left.id.cmp(&right.id));
        use crate::hive_state::{
            HiveAgentSessionProjection, HiveAgentSessionStatus, HiveCodexAdmission,
        };
        use evohime_local_storage::hive_codex_session_store::CodexSessionPhase;
        for agent in &mut active_agents {
            if let Ok(Some(record)) = self.journal.hive_codex_session(&agent.id).await {
                let status = match record.phase {
                    CodexSessionPhase::Reserved => HiveAgentSessionStatus::Starting,
                    CodexSessionPhase::Ready | CodexSessionPhase::Dispatching => {
                        HiveAgentSessionStatus::Waiting
                    }
                    CodexSessionPhase::Running => HiveAgentSessionStatus::Running,
                    CodexSessionPhase::Completed => HiveAgentSessionStatus::Completed,
                    CodexSessionPhase::Failed => HiveAgentSessionStatus::Failed,
                    CodexSessionPhase::Interrupted => HiveAgentSessionStatus::Interrupted,
                    CodexSessionPhase::RecoveryRequired => HiveAgentSessionStatus::RecoveryRequired,
                };
                agent.session = Some(HiveAgentSessionProjection {
                    backend: crate::hive_settings::HiveExecutionBackend::CodexCli,
                    model: record.assignment.model,
                    status,
                    started_at_ms: record.created_at_ms,
                    updated_at_ms: record.updated_at_ms,
                });
            }
        }
        let hive_codex_status = if !settings.hive_execution_backend.is_model_gateway() {
            let unavailable = HiveCodexAdmission {
                available: false,
                limited: false,
                reason: "codex_runtime_unavailable".into(),
                retry_at_ms: None,
            };
            Some(match settings.hive_codex_model.as_deref() {
                Some(model) => tokio::time::timeout(
                    std::time::Duration::from_secs(4),
                    crate::hive_codex_process::admission(model),
                )
                .await
                .unwrap_or(unavailable),
                None => unavailable,
            })
        } else {
            None
        };
        let mut total_active_agents = 0_u16;
        let projects: Vec<crate::hive_state::HiveProjectSummary> = settings
            .projects()
            .iter()
            .map(|project| {
                let active_count = active_by_project
                    .get(&project.project_id)
                    .map(|set| set.len().min(u16::MAX as usize) as u16)
                    .unwrap_or(0);
                let attention_count = attention_by_project
                    .get(&project.project_id)
                    .map(|set| set.len().min(u16::MAX as usize) as u16)
                    .unwrap_or(0);
                let tasks_today = tasks_by_project
                    .get(&project.project_id)
                    .map(|set| set.len().min(u32::MAX as usize) as u32)
                    .unwrap_or(0);
                total_active_agents = total_active_agents.saturating_add(active_count);
                let status = if active_count > 0 {
                    crate::hive_state::HIVE_QUEEN_ACTIVE
                } else {
                    crate::hive_state::HIVE_QUEEN_IDLE
                };
                crate::hive_state::HiveProjectSummary {
                    project_id: project.project_id.clone(),
                    path: project.path.clone(),
                    name: project.name.clone(),
                    permissions: project.permissions,
                    max_parallel_subagents: project.max_parallel_subagents,
                    direct_batch_ceiling: Some(core_direct_batch_ceiling(
                        settings,
                        &project.project_id,
                    )),
                    paused: settings.is_project_paused(&project.project_id),
                    queen: crate::hive_state::HiveQueenState {
                        status: status.into(),
                        name: project.name.clone(),
                        reason: String::new(),
                        wake_at_ms: None,
                    },
                    metrics: crate::hive_state::HiveMetrics {
                        total_agents_online: active_count,
                        active_tasks: active_count,
                        tasks_today,
                        average_task_time_sec: 0,
                        efficiency_percent: 0,
                    },
                    active_agents_count: active_count,
                    attention_count,
                    daily_cost_nano_usd: None,
                    requests_today: 0,
                    survey_stale: true,
                    survey_phase: None,
                    last_scanned_at_ms: None,
                }
            })
            .collect();
        let global_queen_status = if total_active_agents > 0 {
            crate::hive_state::HIVE_QUEEN_ACTIVE
        } else {
            crate::hive_state::HIVE_QUEEN_IDLE
        };
        crate::hive_state::HiveStateSnapshot {
            queen: crate::hive_state::HiveQueenState {
                status: global_queen_status.into(),
                name: crate::hive_state::DEFAULT_QUEEN_NAME.into(),
                reason: String::new(),
                wake_at_ms: None,
            },
            metrics: crate::hive_state::HiveMetrics {
                total_agents_online: total_active_agents,
                active_tasks: total_active_agents,
                ..Default::default()
            },
            limits: crate::hive_state::HiveLimits {
                max_subagents_per_worker: settings.effective_worker_ceiling().min(u16::MAX as u32)
                    as u16,
                max_parallel_subagents: settings.max_parallel_subagents,
                codex_cli_batch_limit: core_codex_batch_limit(settings),
                codex_cli_batch_limit_reason: core_codex_batch_limit(settings)
                    .map(|_| crate::hive_state::HiveCodexBatchLimitReason::Adapter),
            },
            daily_budget_usd: settings.daily_budget_usd,
            watched_repositories: settings
                .all_workspace_paths()
                .into_iter()
                .map(|path| crate::hive_state::WatchedRepoProject {
                    path: path.to_owned(),
                    status: "idle".to_owned(),
                    last_scanned_at_ms: None,
                    current_task: None,
                })
                .collect(),
            project_permissions: settings.project_permissions.clone(),
            projects,
            hive_execution_backend: settings.hive_execution_backend,
            hive_codex_model: settings.hive_codex_model.clone(),
            hive_codex_reasoning_effort: settings.hive_codex_reasoning_effort.clone(),
            hive_codex_status,
            hive_provider_profile: settings.hive_provider_profile.clone(),
            hive_model: settings.hive_model.clone(),
            hive_fallback_provider_profile: settings.hive_fallback_provider_profile.clone(),
            hive_fallback_model: settings.hive_fallback_model.clone(),
            hive_provider_limits: settings.hive_provider_limits,
            hive_request_interval_ms: settings.hive_request_interval_ms,
            hive_fallback_provider_limits: settings.hive_fallback_provider_limits,
            hive_daily_token_quota: settings.hive_daily_token_quota,
            hive_fallback_daily_token_quota: settings.hive_fallback_daily_token_quota,
            hive_token_quota_configured: settings.hive_token_quota_configured,
            hive_fallback_token_quota_configured: settings.hive_fallback_token_quota_configured,
            hive_quota_reset_utc_midnight: settings.hive_quota_reset_utc_midnight,
            hive_fallback_quota_reset_utc_midnight: settings.hive_fallback_quota_reset_utc_midnight,
            hive_provider_configs: settings.effective_provider_configs(false),
            hive_fallback_provider_configs: settings.effective_provider_configs(true),
            hive_limit_settings_by_model: settings.hive_limit_settings_by_model,
            proactive_evolution_enabled: settings.proactive_evolution_enabled,
            autonomous_admission_paused: settings.autonomous_admission_paused,
            hive_reasoning_effort: settings.hive_reasoning_effort.clone(),
            hive_max_context_tokens: settings.hive_max_context_tokens,
            hive_context_compression_tokens: settings.hive_context_compression_tokens,
            local_observation_interval_secs: settings.local_observation_interval_secs,
            llm_dispatch_interval_secs: settings.llm_dispatch_interval_secs,
            active_agents,
            ..Default::default()
        }
    }

    pub(super) async fn hive_observation_status_payload(
        &self,
    ) -> Result<Vec<u8>, serde_json::Error> {
        let mut value = match self.pulse.as_ref() {
            Some(proxy) => match proxy.snapshot().await {
                Ok(snapshot) => serde_json::to_value(snapshot)?,
                Err(_) => return unavailable_observation_status_payload(),
            },
            None => return unavailable_observation_status_payload(),
        };
        if let Some(obj) = value.as_object_mut() {
            let (rate_limits, details) =
                evohime_model_gateway::rate_limit_signal::active_rate_limit_observations();
            obj.insert("rate_limits".into(), serde_json::to_value(rate_limits)?);
            obj.insert("rate_limit_details".into(), serde_json::to_value(details)?);
            // Model-only provider observations are aggregate scheduling hints,
            // not exact HTTP responses or the configured rolling request caps.
            obj.insert(
                "rate_limits_source".into(),
                serde_json::json!("model_aggregate_hint"),
            );
            obj.insert(
                "provider_limit_windows".into(),
                serde_json::to_value(evohime_model_gateway::limit_windows::snapshot())?,
            );
        }
        serde_json::to_vec(&value)
    }

    pub(super) async fn submit_hive_audit(
        &self,
        task_id: &str,
        event_type: &str,
        payload: &[u8],
    ) -> Result<Vec<u8>, String> {
        match evohime_hive_contract::HiveJournalProvider::record_audit(
            &self.journal,
            task_id,
            event_type,
            payload,
        )
        .await
        {
            Ok(()) => serde_json::to_vec(&serde_json::json!({
                "accepted": true,
                "error_code": "",
            }))
            .map_err(|error| error.to_string()),
            Err(error) => serde_json::to_vec(&serde_json::json!({
                "accepted": false,
                "error_code": error.to_string(),
            }))
            .map_err(|serialization_error| serialization_error.to_string()),
        }
    }

    pub(super) async fn prune_hive_signal_records(
        &self,
        event_types: &[String],
        keep_limit: usize,
    ) -> Result<Vec<u8>, String> {
        use evohime_hive_contract::HiveJournalProvider as _;

        let refs: Vec<&str> = event_types.iter().map(String::as_str).collect();
        self.journal.prune_signal_records(&refs, keep_limit).await;
        serde_json::to_vec(&serde_json::json!({
            "accepted": true,
        }))
        .map_err(|error| error.to_string())
    }

    pub(super) async fn get_hive_model_usage(
        &self,
        request: &generated::GetHiveModelUsageCommand,
    ) -> Result<Vec<u8>, String> {
        let (rate_limits, rate_limit_details) =
            evohime_model_gateway::rate_limit_signal::active_rate_limit_observations();
        match request.operation.as_str() {
            "hive_routes" => {
                // Observation needs live routing metadata, never executable credentials.
                // Only the two isolated Hive routes may cross this Core IPC boundary.
                let mut routes = std::collections::HashMap::new();
                if let Some(config) = self.gateway_config_snapshot() {
                    for route_name in ["hive", "hive_fallback"] {
                        if let Some(route) = config
                            .routes
                            .get(route_name)
                            .filter(|route| route.configured())
                        {
                            let mut public_route = route.clone();
                            public_route.literouter.api_key = "configured".into();
                            public_route.literouter.base_url = "configured".into();
                            public_route.provider_account_id = None;
                            public_route.provider_credential_binding = None;
                            public_route.local_tool_capabilities.clear();
                            routes.insert(route_name.to_owned(), public_route);
                        }
                    }
                }
                serde_json::to_vec(&serde_json::json!({
                    "ok": true,
                    "routes": routes,
                }))
                .map_err(|error| error.to_string())
            }
            "dispatch_windows" => {
                match evohime_hive_contract::HiveJournalProvider::model_dispatch_windows(
                    &self.journal,
                    &request.provider,
                    &request.model,
                    request.now_ms,
                    request.minute_window_ms,
                    request.hour_window_ms,
                    request.day_window_ms,
                )
                .await
                {
                    Ok(windows) => serde_json::to_vec(&serde_json::json!({
                        "ok": true,
                        "windows": windows,
                        "rate_limits": rate_limits,
                        "rate_limit_details": rate_limit_details,
                    }))
                    .map_err(|error| error.to_string()),
                    Err(error) => serde_json::to_vec(&serde_json::json!({
                        "ok": false,
                        "error_code": error.to_string(),
                        "rate_limits": rate_limits,
                        "rate_limit_details": rate_limit_details,
                    }))
                    .map_err(|serialization_error| serialization_error.to_string()),
                }
            }
            "model_usage" => {
                match evohime_hive_contract::HiveJournalProvider::model_usage_since(
                    &self.journal,
                    request.start_ms,
                    &request.provider,
                    &request.model,
                )
                .await
                {
                    Ok(usage) => serde_json::to_vec(&serde_json::json!({
                        "ok": true,
                        "usage": usage,
                        "rate_limits": rate_limits,
                        "rate_limit_details": rate_limit_details,
                    }))
                    .map_err(|error| error.to_string()),
                    Err(error) => serde_json::to_vec(&serde_json::json!({
                        "ok": false,
                        "error_code": error.to_string(),
                        "rate_limits": rate_limits,
                        "rate_limit_details": rate_limit_details,
                    }))
                    .map_err(|serialization_error| serialization_error.to_string()),
                }
            }
            "route_tokens" => match evohime_hive_contract::HiveJournalProvider::route_tokens_since(
                &self.journal,
                request.start_ms,
                &request.route_scope,
            )
            .await
            {
                Ok(tokens) => serde_json::to_vec(&serde_json::json!({
                    "ok": true,
                    "tokens": tokens,
                    "rate_limits": rate_limits,
                    "rate_limit_details": rate_limit_details,
                }))
                .map_err(|error| error.to_string()),
                Err(error) => serde_json::to_vec(&serde_json::json!({
                    "ok": false,
                    "error_code": error.to_string(),
                    "rate_limits": rate_limits,
                    "rate_limit_details": rate_limit_details,
                }))
                .map_err(|serialization_error| serialization_error.to_string()),
            },
            "route_model_tokens" => {
                match evohime_hive_contract::HiveJournalProvider::route_model_tokens_since(
                    &self.journal,
                    request.start_ms,
                    &request.route_scope,
                )
                .await
                {
                    Ok(models) => serde_json::to_vec(&serde_json::json!({
                        "ok": true,
                        "models": models,
                        "rate_limits": rate_limits,
                        "rate_limit_details": rate_limit_details,
                    }))
                    .map_err(|error| error.to_string()),
                    Err(error) => serde_json::to_vec(&serde_json::json!({
                        "ok": false,
                        "error_code": error.to_string(),
                        "rate_limits": rate_limits,
                        "rate_limit_details": rate_limit_details,
                    }))
                    .map_err(|serialization_error| serialization_error.to_string()),
                }
            }
            other => serde_json::to_vec(&serde_json::json!({
                "ok": false,
                "error_code": format!("unsupported get_hive_model_usage operation: {other}"),
                "rate_limits": rate_limits,
                "rate_limit_details": rate_limit_details,
            }))
            .map_err(|error| error.to_string()),
        }
    }

    pub(super) async fn manage_worktree_lease(
        &self,
        request: &generated::ManageWorktreeLeaseCommand,
    ) -> Result<Vec<u8>, String> {
        use evohime_hive_contract::HiveJournalProvider as _;

        match request.operation.as_str() {
            "register" => {
                self.journal
                    .register_worktree_lease(evohime_hive_contract::HiveWorktreeLeaseRequest {
                        worktree_id: request.worktree_id.clone(),
                        task_id: request.task_id.clone(),
                        base_root: request.base_root.clone(),
                        branch: request.branch.clone(),
                        root_ref: request.root_ref.clone(),
                        base_commit: request.base_commit.clone(),
                    })
                    .await;
                serde_json::to_vec(&serde_json::json!({
                    "accepted": true,
                }))
                .map_err(|error| error.to_string())
            }
            "cleanup_pending" => {
                self.journal
                    .mark_worktree_cleanup_pending(&request.worktree_id)
                    .await;
                serde_json::to_vec(&serde_json::json!({
                    "accepted": true,
                }))
                .map_err(|error| error.to_string())
            }
            "has_active_run" => {
                let active_task = match &self.coordinator {
                    Some(coordinator) => coordinator.has_active_task(&request.task_id).await,
                    None => false,
                };
                let active = active_task
                    || evohime_hive_contract::HiveJournalProvider::has_active_workflow_run(
                        &self.journal,
                        &request.task_id,
                    )
                    .await;
                serde_json::to_vec(&serde_json::json!({
                    "accepted": true,
                    "active": active,
                }))
                .map_err(|error| error.to_string())
            }
            other => serde_json::to_vec(&serde_json::json!({
                "accepted": false,
                "error_code": format!("unsupported manage_worktree_lease operation: {other}"),
            }))
            .map_err(|error| error.to_string()),
        }
    }

    pub(super) async fn filter_hive_root_tasks(
        &self,
        roots: Vec<String>,
    ) -> Result<Vec<u8>, String> {
        use evohime_hive_contract::HiveJournalProvider as _;

        let filtered = self.journal.filter_hive_root_tasks(roots).await;
        serde_json::to_vec(&serde_json::json!({
            "roots": filtered,
        }))
        .map_err(|error| error.to_string())
    }

    pub(super) async fn hive_project_lifecycle(
        &self,
        request: &generated::HiveProjectLifecycleCommand,
    ) -> Result<Vec<u8>, String> {
        let mut settings = self.journal.hive_settings().await?;
        let op = request.operation.trim();
        let permissions: Option<crate::hive_settings::HiveProjectPermissions> =
            if request.permissions_json.trim().is_empty() {
                None
            } else {
                Some(
                    serde_json::from_str(&request.permissions_json)
                        .map_err(|error| format!("invalid permissions_json: {error}"))?,
                )
            };
        let result = match op {
            "register" => {
                let perms = permissions.unwrap_or_default();
                let name = (!request.name.trim().is_empty()).then_some(request.name.as_str());
                let project = settings
                    .register_project(&request.path, name, perms)
                    .map_err(|error| error.to_string())?
                    .clone();
                self.journal.save_hive_settings(&settings).await?;
                self.notify_observation_settings_changed();
                serde_json::json!({
                    "accepted": true,
                    "operation": "register",
                    "project": project,
                    "error_code": "",
                })
            }
            "update" => {
                let path = (!request.path.trim().is_empty()).then_some(request.path.as_str());
                let name = (!request.name.trim().is_empty()).then_some(request.name.as_str());
                let project = settings
                    .update_project(&request.project_id, path, name, permissions)
                    .map_err(|error| error.to_string())?
                    .clone();
                self.journal.save_hive_settings(&settings).await?;
                self.notify_observation_settings_changed();
                serde_json::json!({
                    "accepted": true,
                    "operation": "update",
                    "project": project,
                    "error_code": "",
                })
            }
            "start" => {
                if !request.path.trim().is_empty()
                    || !request.name.trim().is_empty()
                    || permissions.is_some()
                {
                    return Err("start accepts only project_id".to_owned());
                }
                let (settings_revision, project) =
                    self.journal.start_hive_project(&request.project_id).await?;
                self.notify_observation_settings_changed();
                serde_json::json!({
                    "accepted": true,
                    "operation": "start",
                    "project_id": request.project_id,
                    "paused": false,
                    "settings_revision": settings_revision,
                    "lifecycle_receipt": {
                        "operation": "start",
                        "project_id": request.project_id,
                        "settings_revision": settings_revision,
                        "paused": false,
                        "allow_autonomous_pulse": project.permissions.allow_autonomous_pulse,
                    },
                    "error_code": "",
                })
            }
            "pause" | "resume" => {
                if !request.path.trim().is_empty()
                    || !request.name.trim().is_empty()
                    || permissions.is_some()
                {
                    return Err("pause/resume accepts only project_id".to_owned());
                }
                let paused = op == "pause";
                let settings_revision = self
                    .journal
                    .set_hive_project_paused(&request.project_id, paused)
                    .await?;
                self.notify_observation_settings_changed();
                serde_json::json!({
                    "accepted": true,
                    "operation": op,
                    "project_id": request.project_id,
                    "paused": paused,
                    "settings_revision": settings_revision,
                    "lifecycle_receipt": {
                        "operation": op,
                        "project_id": request.project_id,
                        "settings_revision": settings_revision,
                        "paused": paused,
                    },
                    "error_code": "",
                })
            }
            "remove" => {
                use evohime_hive_contract::HiveJournalProvider as _;

                let removed = settings.remove_project(&request.project_id);
                if removed.is_none() {
                    return serde_json::to_vec(&serde_json::json!({
                        "accepted": false,
                        "operation": "remove",
                        "error_code": format!("unknown project_id: {}", request.project_id),
                    }))
                    .map_err(|error| error.to_string());
                }
                let mut tasks_to_drain = std::collections::BTreeSet::<String>::new();
                if let Ok(events) = self.journal.replay_events(0, 512).await {
                    let mut running_children = std::collections::HashMap::<String, String>::new();
                    for event in events {
                        if event.event_type != "child.workflow" {
                            continue;
                        }
                        if let Ok(val) = serde_json::from_slice::<serde_json::Value>(&event.payload)
                        {
                            if val.get("project_id").and_then(serde_json::Value::as_str)
                                != Some(request.project_id.as_str())
                            {
                                continue;
                            }
                            let Some(child_id) = val
                                .get("child_task_id")
                                .and_then(serde_json::Value::as_str)
                                .map(str::to_owned)
                            else {
                                continue;
                            };
                            let state = val
                                .get("state")
                                .and_then(serde_json::Value::as_str)
                                .unwrap_or_default();
                            if state == "running" {
                                let parent_id = val
                                    .get("parent_task_id")
                                    .and_then(serde_json::Value::as_str)
                                    .unwrap_or(event.task_id.as_str())
                                    .to_owned();
                                running_children.insert(child_id, parent_id);
                            } else {
                                running_children.remove(&child_id);
                            }
                        }
                    }
                    for (child_id, parent_id) in running_children {
                        tasks_to_drain.insert(parent_id);
                        tasks_to_drain.insert(child_id);
                    }
                }
                let drained_tasks: Vec<String> = tasks_to_drain.into_iter().collect();
                if let Some(coordinator) = &self.coordinator {
                    for task_id in &drained_tasks {
                        let _ = coordinator
                            .dispatch(crate::CoreCommand::StopTask {
                                task_id: task_id.clone(),
                            })
                            .await;
                    }
                }
                self.journal
                    .save_hive_settings_removing_projects(
                        &settings,
                        std::slice::from_ref(&request.project_id),
                    )
                    .await?;
                self.notify_observation_settings_changed();
                serde_json::json!({
                    "accepted": true,
                    "operation": "remove",
                    "project": removed,
                    "drained_tasks": drained_tasks,
                    "error_code": "",
                })
            }
            other => serde_json::json!({
                "accepted": false,
                "operation": other,
                "error_code": format!("unsupported lifecycle operation: {other}"),
            }),
        };
        serde_json::to_vec(&result).map_err(|error| error.to_string())
    }

    pub(super) async fn replay_hive_projection_events(
        &self,
        request: &generated::ReplayHiveProjectionEventsCommand,
    ) -> Result<Vec<u8>, String> {
        use evohime_hive_contract::HiveJournalProvider as _;

        let limit = (request.limit as usize).clamp(1, 512);
        let types: Vec<&str> = if request.event_types.is_empty() {
            evohime_hive_contract::HIVE_PROJECTION_EVENT_TYPES.to_vec()
        } else {
            request.event_types.iter().map(String::as_str).collect()
        };
        let events = self
            .journal
            .replay_recent_events_by_types(&types, limit)
            .await
            .map_err(|error| error.to_string())?;
        serde_json::to_vec(&serde_json::json!({
            "events": events,
        }))
        .map_err(|error| error.to_string())
    }

    pub(super) async fn hive_project_detail(
        &self,
        request: &generated::HiveProjectDetailCommand,
    ) -> Result<Vec<u8>, String> {
        use evohime_hive_contract::HiveJournalProvider as _;

        let settings = self.journal.hive_settings().await.unwrap_or_default();
        let project = settings.project_by_id(&request.project_id).cloned();
        let history = if project.is_some() {
            Some(self.hive_activity_summary(&request.project_id).await?)
        } else {
            None
        };
        let mut active_agents = Vec::new();
        let mut chat_events = Vec::new();
        if project.is_some() && request.include_agents {
            if let Ok(events) = self
                .journal
                .replay_recent_events_by_types(
                    evohime_hive_contract::HIVE_PROJECTION_EVENT_TYPES,
                    512,
                )
                .await
            {
                let mut seen_children =
                    std::collections::HashMap::<String, crate::hive_state::HiveActiveAgent>::new();
                for event in events {
                    if event.event_type != "child.workflow" {
                        if matches!(
                            event.event_type.as_str(),
                            "task.completed" | "task.failed" | "task.stopped"
                        ) && !event.task_id.trim().is_empty()
                        {
                            seen_children
                                .retain(|id, _| !hive_task_is_same_or_child(id, &event.task_id));
                        }
                        continue;
                    }
                    if let Ok(val) = serde_json::from_slice::<serde_json::Value>(&event.payload) {
                        let event_project =
                            val.get("project_id").and_then(serde_json::Value::as_str);
                        if event_project != Some(request.project_id.as_str()) {
                            continue;
                        }
                        let Some(child_id) = val
                            .get("child_task_id")
                            .and_then(serde_json::Value::as_str)
                            .map(str::to_owned)
                        else {
                            continue;
                        };
                        let state = val
                            .get("state")
                            .and_then(serde_json::Value::as_str)
                            .unwrap_or_default();
                        if state == "running" {
                            let role = val
                                .get("role")
                                .and_then(serde_json::Value::as_str)
                                .unwrap_or("worker")
                                .to_owned();
                            let display_name = val
                                .get("display_name")
                                .and_then(serde_json::Value::as_str)
                                .map(str::to_owned);
                            seen_children.insert(
                                child_id.clone(),
                                crate::hive_state::HiveActiveAgent {
                                    id: child_id,
                                    display_name,
                                    role,
                                    current_action: "running".into(),
                                    depth: val
                                        .get("depth")
                                        .and_then(serde_json::Value::as_u64)
                                        .unwrap_or(1)
                                        as u8,
                                    spawned_subagents: 0,
                                    ceiling: 1,
                                    session: None,
                                    project_id: Some(request.project_id.clone()),
                                },
                            );
                        } else {
                            seen_children.remove(&child_id);
                        }
                    }
                }
                active_agents = seen_children.into_values().take(64).collect();
            }
        }
        if project.is_some() && request.include_chat {
            let latest = self.journal.latest_sequence().await;
            let after = latest.saturating_sub(511);
            if let Ok(events) = self.journal.replay_events(after, 512).await {
                let chat_limit = request.chat_limit.clamp(1, 200) as usize;
                for event in events {
                    if event.event_type.starts_with("hive.") && chat_events.len() < chat_limit {
                        if let Ok(val) = serde_json::from_slice::<serde_json::Value>(&event.payload)
                        {
                            if val.get("project_id").and_then(serde_json::Value::as_str)
                                == Some(request.project_id.as_str())
                            {
                                chat_events.push(serde_json::json!({
                                    "sequence_id": event.sequence_id,
                                    "task_id": event.task_id,
                                    "event_type": event.event_type,
                                    "payload": val,
                                    "created_at_ms": event.created_at_ms,
                                }));
                            }
                        }
                    }
                }
            }
        }
        serde_json::to_vec(&serde_json::json!({
            "project_id": request.project_id,
            "found": project.is_some(),
            "project": project,
            "active_agents": active_agents,
            "chat_events": chat_events,
            "history": history,
        }))
        .map_err(|error| error.to_string())
    }

    async fn hive_activity_summary(&self, project_id: &str) -> Result<serde_json::Value, String> {
        const LIMIT: usize = 50_001;
        const EVENT_TYPES: &[&str] = &[
            "hive.task.scope",
            "child.workflow",
            "task.started",
            "task.completed",
            "task.failed",
            "task.stopped",
            "tool.started",
            "tool.telemetry",
            "hive.codex.turn_acknowledged",
            "hive.survey.workspace_basis",
            "task.delivery_result",
            "task.efficiency.final",
        ];
        const DAY_MS: i64 = 24 * 60 * 60 * 1000;
        let generated_at_ms = crate::task_memory::now_millis() as i64;
        let events = self
            .journal
            .replay_events_since_ms(
                generated_at_ms.saturating_sub(30 * DAY_MS),
                EVENT_TYPES,
                LIMIT,
            )
            .await
            .map_err(|error| error.to_string())?;
        let truncated = events.len() == LIMIT;
        let project_by_task = hive_project_task_map(&events);
        let model_activity = match self.journal.checkout_read_database().await {
            Ok(lease) => tokio::task::spawn_blocking(move || {
                lease
                    .database()
                    .map_or_else(hive_usage::HiveModelActivity::default, |database| {
                        hive_usage::HiveModelActivity::read(
                            database.connection(),
                            generated_at_ms.saturating_sub(30 * DAY_MS),
                            generated_at_ms,
                        )
                    })
            })
            .await
            .unwrap_or_default(),
            Err(_) => hive_usage::HiveModelActivity::default(),
        };
        let mut periods = serde_json::Map::new();
        for (period, duration_ms) in [
            ("day", DAY_MS),
            ("week", 7 * DAY_MS),
            ("month", 30 * DAY_MS),
        ] {
            let start_ms = generated_at_ms.saturating_sub(duration_ms);
            let mut started = std::collections::HashSet::new();
            let mut completed = std::collections::HashSet::new();
            let mut completion_statuses = std::collections::BTreeMap::new();
            let mut failed = std::collections::HashSet::new();
            let mut task_failures = std::collections::BTreeMap::new();
            let mut child_failures = std::collections::BTreeMap::new();
            let mut stopped = std::collections::HashSet::new();
            let mut delegated = std::collections::HashSet::new();
            let mut file_paths = std::collections::HashSet::new();
            let mut file_write_calls = 0_u64;
            let mut successful_file_writes = 0_u64;
            let mut command_calls = 0_u64;
            let mut read_calls = 0_u64;
            let mut tool_calls = 0_u64;
            for event in &events {
                if !hive_event_in_window(&event.created_at, start_ms)
                    || project_by_task.get(&event.task_id).map(String::as_str) != Some(project_id)
                {
                    continue;
                }
                let Some(body) = hive_event_body(&event.payload) else {
                    continue;
                };
                match event.event_type.as_str() {
                    "task.started" => {
                        started.insert(event.task_id.as_str());
                    }
                    "task.completed" => {
                        completed.insert(event.task_id.as_str());
                        completion_statuses.insert(
                            event.task_id.as_str(),
                            hive_summary_completion_status(&body),
                        );
                    }
                    "task.failed" => {
                        failed.insert(event.task_id.as_str());
                        task_failures.insert(
                            event.task_id.clone(),
                            hive_summary_failure_row(&event.created_at, "failed", None, &body),
                        );
                    }
                    "task.stopped" => {
                        stopped.insert(event.task_id.as_str());
                    }
                    "child.workflow" => {
                        if let Some(child_id) = body.get("child_task_id").and_then(|v| v.as_str()) {
                            delegated.insert(child_id.to_owned());
                            // The child record is independently bound to this
                            // project. A later observed state supersedes an
                            // earlier failure on the same child in this period.
                            if body.get("project_id").and_then(|v| v.as_str()) == Some(project_id)
                                && project_by_task.get(child_id).map(String::as_str)
                                    == Some(project_id)
                            {
                                let state = body
                                    .get("state")
                                    .and_then(|v| v.as_str())
                                    .unwrap_or_default();
                                if matches!(state, "failed" | "rejected" | "timed_out") {
                                    child_failures.insert(
                                        child_id.to_owned(),
                                        hive_summary_failure_row(
                                            &event.created_at,
                                            state,
                                            body.get("role").and_then(|v| v.as_str()),
                                            &body,
                                        ),
                                    );
                                } else {
                                    child_failures.remove(child_id);
                                }
                            }
                        }
                    }
                    "tool.started" => {
                        let tool_name = body
                            .get("tool_name")
                            .and_then(|v| v.as_str())
                            .unwrap_or_default()
                            .to_ascii_lowercase();
                        if tool_name.is_empty() {
                            continue;
                        }
                        tool_calls = tool_calls.saturating_add(1);
                        if is_hive_file_write_tool(&tool_name) {
                            file_write_calls = file_write_calls.saturating_add(1);
                            if let Some(path) = hive_tool_target_path(&body) {
                                file_paths.insert(path.to_ascii_lowercase());
                            }
                        } else if is_hive_command_tool(&tool_name) {
                            command_calls = command_calls.saturating_add(1);
                        } else if is_hive_read_tool(&tool_name) {
                            read_calls = read_calls.saturating_add(1);
                        }
                    }
                    "tool.telemetry" => {
                        let tool_name = body
                            .get("tool_name")
                            .and_then(|v| v.as_str())
                            .unwrap_or_default()
                            .to_ascii_lowercase();
                        if is_hive_file_write_tool(&tool_name)
                            && body.get("ok").and_then(|v| v.as_bool()) == Some(true)
                        {
                            successful_file_writes = successful_file_writes.saturating_add(1);
                        }
                    }
                    _ => {}
                }
            }
            let count_completion = |status| {
                completion_statuses
                    .values()
                    .filter(|value| **value == status)
                    .count()
            };
            let report = serde_json::json!({
                "tasks_started": started.len(),
                "tasks_completed": completed.len(),
                "tasks_successful": count_completion("successful"),
                "tasks_partial": count_completion("partial"),
                "tasks_budget_exhausted": count_completion("budget_exhausted"),
                "tasks_waiting_for_ci": count_completion("waiting_for_ci"),
                "tasks_other_completion": count_completion("unknown"),
                "tasks_failed": failed.len(),
                "tasks_stopped": stopped.len(),
                "child_failures": child_failures.len(),
                "task_failure_details": hive_summary_latest_failures(task_failures),
                "child_failure_details": hive_summary_latest_failures(child_failures),
                "delegated_agents": delegated.len(),
                "files_targeted": file_paths.len(),
                "file_write_calls": file_write_calls,
                "successful_file_writes": successful_file_writes,
                "command_calls": command_calls,
                "read_calls": read_calls,
                "tool_calls": tool_calls,
                "model_activity": model_activity.project(
                    &project_by_task, project_id, start_ms, generated_at_ms,
                    hive_usage::codex_turn_count(
                        &events, &project_by_task, project_id, start_ms, generated_at_ms,
                    ),
                ),
            });
            periods.insert(period.to_owned(), report);
        }
        let active_root_ids = match &self.coordinator {
            Some(coordinator) => Some(coordinator.active_hive_task_ids(project_id).await),
            None => None,
        };
        let task_runs = hive_task_runs_projection(
            &events,
            project_id,
            active_root_ids.as_deref(),
            truncated,
            generated_at_ms,
        );
        Ok(serde_json::json!({
            "schema_version": 1,
            "project_id": project_id,
            "truncated": truncated,
            "periods": periods,
            "task_runs": task_runs,
        }))
    }
}

/// Read-only, bounded recent run/assignment receipts. The existing journal
/// does not prove a complete mandatory plan: this is explicitly not a progress
/// denominator. Active roots come from the coordinator, not stale "running"
/// events. Historical roots require the exact persisted project scope.
fn hive_task_runs_projection(
    events: &[evohime_local_storage::EventRecord],
    project_id: &str,
    active_root_ids: Option<&[String]>,
    truncated: bool,
    generated_at_ms: i64,
) -> serde_json::Value {
    use std::collections::{BTreeMap, HashSet};
    const RUN_LIMIT: usize = 8;
    const CHILD_LIMIT: usize = 64;
    let active: HashSet<&str> = active_root_ids
        .unwrap_or_default()
        .iter()
        .map(String::as_str)
        .collect();
    let mut scoped = BTreeMap::<String, i64>::new();
    let mut ambiguous = HashSet::<String>::new();
    for event in events
        .iter()
        .filter(|event| event.event_type == "hive.task.scope")
    {
        let Some(body) = hive_event_body(&event.payload) else {
            continue;
        };
        let Some(scope) = body.get("project_id").and_then(|value| value.as_str()) else {
            continue;
        };
        if scope == project_id && !event.task_id.is_empty() && event.task_id.len() <= 256 {
            scoped.insert(event.task_id.clone(), event.sequence_id);
        } else {
            ambiguous.insert(event.task_id.clone());
        }
    }
    scoped.retain(|id, _| !ambiguous.contains(id));
    // The coordinator owns an active root's project even if the bounded
    // history omitted its scope record. Never include a conflicting journal ID.
    for id in &active {
        if id.len() <= 256 && !ambiguous.contains(*id) {
            scoped.entry((*id).to_owned()).or_insert(0);
        }
    }
    let all_root_ids: HashSet<_> = events
        .iter()
        .filter(|event| event.event_type == "hive.task.scope")
        .map(|event| event.task_id.clone())
        .chain(scoped.keys().cloned())
        .collect();
    let mut roots: Vec<_> = scoped.into_iter().collect();
    roots.sort_by(|(left_id, left_seq), (right_id, right_seq)| {
        active
            .contains(right_id.as_str())
            .cmp(&active.contains(left_id.as_str()))
            .then_with(|| right_seq.cmp(left_seq))
            .then_with(|| left_id.cmp(right_id))
    });
    let omitted_runs = roots.len() > RUN_LIMIT;
    roots.truncate(RUN_LIMIT);
    let at = |event: &evohime_local_storage::EventRecord| {
        chrono::DateTime::parse_from_rfc3339(&event.created_at)
            .ok()
            .map(|value| value.timestamp_millis())
    };
    // Parse child records once. A direct Core receipt is bound to the exact
    // audit parent and project; typed workflow receipts inherit the exact root
    // scope only when their original schema omits a project identifier.
    let selected_roots: HashSet<_> = roots.iter().map(|(id, _)| id.clone()).collect();
    let mut children_by_root =
        BTreeMap::<String, BTreeMap<String, (i64, bool, serde_json::Value)>>::new();
    let mut conflicting_children = HashSet::<String>::new();
    let mut child_parents = BTreeMap::<String, String>::new();
    for event in events
        .iter()
        .filter(|event| event.event_type == "child.workflow")
    {
        let Some(body) = hive_event_body(&event.payload) else {
            continue;
        };
        let Some(id) = body.get("child_task_id").and_then(|value| value.as_str()) else {
            continue;
        };
        let Some(parent) = body.get("parent_task_id").and_then(|value| value.as_str()) else {
            continue;
        };
        if id.is_empty() || id.len() > 256 || parent.len() > 256 || all_root_ids.contains(id) {
            continue;
        }
        if let Some(previous) = child_parents.get(id) {
            if previous != parent {
                conflicting_children.insert(id.to_owned());
            }
        } else {
            child_parents.insert(id.to_owned(), parent.to_owned());
        }
        if !selected_roots.contains(parent) {
            continue;
        }
        let event_project = body.get("project_id").and_then(|value| value.as_str());
        if event_project.is_some_and(|scope| scope != project_id) {
            conflicting_children.insert(id.to_owned());
            continue;
        }
        let source = body.get("receipt_source").and_then(|value| value.as_str());
        let direct_prefix = format!("{parent}:role-");
        let direct_id = id.starts_with(direct_prefix.as_str())
            && id
                .len()
                .checked_sub(36)
                .and_then(|index| id.get(index..))
                .is_some_and(|suffix| uuid::Uuid::parse_str(suffix).is_ok());
        let trusted = event.task_id == parent
            && match source {
                Some("core.hive_delegate.v1") => event_project == Some(project_id) && direct_id,
                Some("core.child_projection.v1") => true,
                _ => false,
            };
        let raw_state = body.get("state").and_then(|value| value.as_str());
        let rows = children_by_root.entry(parent.to_owned()).or_default();
        let prior = rows.get(id);
        // Startup reconciliation is the sole generic daemon write. An abort
        // can retire a known live receipt, but must never add a child or
        // downgrade an already terminal accepted report.
        let reconciled_abort = source.is_none()
            && raw_state == Some("aborted")
            && (event.task_id == parent || event.task_id == id)
            && prior.is_some_and(|(_, verified, row)| {
                *verified
                    && matches!(
                        row["status"].as_str(),
                        Some("running" | "queued" | "blocked" | "unknown")
                    )
            });
        if !trusted
            && !reconciled_abort
            && (event_project != Some(project_id)
                || event.task_id != parent
                || prior.is_some_and(|(_, verified, _)| *verified))
        {
            continue;
        }
        let verified = trusted || reconciled_abort;
        let state = if !verified {
            // Before the generic audit admission was closed, matching legacy
            // payloads could be externally submitted. Retain the identity as
            // an unverified journal observation; never count it as accepted.
            "unknown"
        } else {
            match raw_state {
                Some("running") => "running",
                Some("queued" | "ready" | "assigned" | "pending") => "queued",
                Some("accepted") => "accepted",
                Some("completed" | "submitted" | "reported") => "reported",
                Some("partial" | "needs_revision" | "revise_plan" | "rejected") => "partial",
                Some("failed" | "timed_out" | "dead_letter") => "failed",
                Some("cancelled" | "canceled" | "aborted") => "stopped",
                Some("blocked" | "waiting_approval") => "blocked",
                _ => "unknown",
            }
        };
        let role = body
            .get("role")
            .and_then(|value| value.as_str())
            .filter(|role| {
                matches!(
                    *role,
                    "researcher"
                        | "planner"
                        | "architect"
                        | "reviewer"
                        | "implementer"
                        | "tester"
                        | "releaser"
                        | "worker"
                )
            });
        let first_sequence = prior.map(|row| row.0).unwrap_or(event.sequence_id);
        rows.insert(
            id.to_owned(),
            (
                first_sequence,
                verified,
                serde_json::json!({
                    "id": id, "role": role, "status": state, "updated_at_ms": at(event),
                    "receipt_verified": verified,
                }),
            ),
        );
    }
    let mut runs = Vec::new();
    for (root_id, scope_sequence) in roots {
        let live = active.contains(root_id.as_str());
        let mut start = None;
        let mut terminal = None::<(&str, Option<i64>)>;

        // Direct assignments alone are exact for the current root; deeper
        // assignments require an independently proven parent chain.
        for event in events {
            if event.task_id == root_id {
                match event.event_type.as_str() {
                    "task.started" => start = at(event),
                    "task.failed" => terminal = Some(("failed", at(event))),
                    "task.stopped" => terminal = Some(("stopped", at(event))),
                    "task.completed" => {
                        let outcome = hive_event_body(&event.payload).and_then(|body| {
                            body.get("terminal_status")
                                .and_then(|value| value.as_str())
                                .map(str::to_owned)
                        });
                        let status = match outcome.as_deref() {
                            Some("completed" | "success") => "successful",
                            Some("partial") => "partial",
                            Some("budget_exhausted") => "budget_exhausted",
                            Some("waiting_for_ci") => "waiting_for_ci",
                            Some("cancelled" | "canceled") => "stopped",
                            _ if confirmed_implicit_survey_completion(
                                events,
                                project_id,
                                scope_sequence,
                                event,
                            ) =>
                            {
                                "successful"
                            }
                            _ => "completed_unverified",
                        };
                        terminal = Some((status, at(event)));
                    }
                    _ => {}
                }
            }
        }
        let mut child_rows = children_by_root.remove(&root_id).unwrap_or_default();
        child_rows.retain(|id, _| !conflicting_children.contains(id));
        let (status, ended_at_ms) = if live {
            // Terminal receipt may have been recorded just before the
            // coordinator released the task. Prefer the actual receipt.
            terminal.unwrap_or(("running", None))
        } else {
            terminal.unwrap_or(("unknown", None))
        };
        let mut children: Vec<_> = child_rows.into_values().collect();
        children.sort_by_key(|row| row.0);
        let omitted_children = children.len() > CHILD_LIMIT;
        children.truncate(CHILD_LIMIT);
        let children: Vec<_> = children
            .into_iter()
            .map(|(_, _, mut row)| {
                if status != "running"
                    && matches!(row["status"].as_str(), Some("running" | "queued"))
                {
                    row["status"] = serde_json::json!("unknown");
                }
                row
            })
            .collect();
        runs.push(serde_json::json!({
            "id": root_id, "status": status, "started_at_ms": start, "ended_at_ms": ended_at_ms,
            "children": children, "children_truncated": truncated || omitted_children,
            "plan_complete": false,
        }));
    }
    serde_json::json!({
        "schema_version": 1,
        "project_id": project_id,
        "generated_at_ms": generated_at_ms,
        "live_available": active_root_ids.is_some()
            && !active.iter().any(|id| id.len() > 256 || ambiguous.contains(*id)),
        "truncated": truncated || omitted_runs,
        "runs": runs,
    })
}

/// A normal Core TaskCompleted serializes its optional terminal status as
/// null. Do not blanket-promote missing/unknown statuses in the task panel:
/// only recognize this implicit Survey outcome with matching persisted
/// dispatch basis, exact Core terminal identity and verified read-only delivery.
/// No model-written final answer or claimed map text participates.
fn confirmed_implicit_survey_completion(
    events: &[evohime_local_storage::EventRecord],
    project_id: &str,
    scope_sequence: i64,
    terminal: &evohime_local_storage::EventRecord,
) -> bool {
    let task_id = terminal.task_id.as_str();
    if scope_sequence <= 0
        || !task_id.starts_with("eva-pulse-")
        || terminal.sequence_id <= scope_sequence
        || terminal.event_type != "task.completed"
    {
        return false;
    }
    let Ok(payload) = serde_json::from_slice::<serde_json::Value>(&terminal.payload) else {
        return false;
    };
    let Some(body) = payload
        .get("TaskCompleted")
        .and_then(serde_json::Value::as_object)
    else {
        return false;
    };
    if body.get("task_id").and_then(serde_json::Value::as_str) != Some(task_id)
        || body.get("terminal_status") != Some(&serde_json::Value::Null)
        || body
            .get("final_message")
            .and_then(serde_json::Value::as_str)
            .is_none()
        || payload
            .get("task_id")
            .is_some_and(|id| id.as_str() != Some(task_id))
    {
        return false;
    }

    // Survey's authenticated daemon records the isolated workspace basis
    // before Core records the project scope. Missing or ambiguous evidence
    // stays unverified, including when a bounded journal window omitted it.
    let mut bases = events.iter().filter(|event| {
        event.task_id == task_id
            && event.event_type == "hive.survey.workspace_basis"
            && event.sequence_id < terminal.sequence_id
    });
    let Some(basis) = bases.next() else {
        return false;
    };
    if bases.next().is_some() || basis.sequence_id >= scope_sequence {
        return false;
    }
    let Ok(basis) = serde_json::from_slice::<serde_json::Value>(&basis.payload) else {
        return false;
    };
    let valid_commit = basis
        .get("base_commit")
        .and_then(serde_json::Value::as_str)
        .is_some_and(|sha| {
            matches!(sha.len(), 40 | 64) && sha.bytes().all(|byte| byte.is_ascii_hexdigit())
        });
    if basis.get("project_id").and_then(serde_json::Value::as_str) != Some(project_id)
        || !valid_commit
        || !basis
            .get("worktree_id")
            .and_then(serde_json::Value::as_str)
            .is_some_and(|id| !id.is_empty())
        || !basis
            .get("root")
            .and_then(serde_json::Value::as_str)
            .is_some_and(|path| !path.is_empty())
    {
        return false;
    }

    // Select the latest delivery receipt after the most recent start and
    // before this exact terminal. Do not reuse a receipt across continuations
    // or a newer run. The matching efficiency-final may precede the terminal
    // (coordinator-driven completion) or follow it (direct completion).
    let Some(start) = events
        .iter()
        .filter(|event| {
            event.task_id == task_id
                && event.event_type == "task.started"
                && event.sequence_id > scope_sequence
                && event.sequence_id < terminal.sequence_id
        })
        .map(|event| event.sequence_id)
        .max()
    else {
        return false;
    };
    let Some(delivery) = events
        .iter()
        .filter(|event| {
            event.task_id == task_id
                && event.event_type == "task.delivery_result"
                && event.sequence_id > start
                && event.sequence_id < terminal.sequence_id
        })
        .max_by_key(|event| event.sequence_id)
    else {
        return false;
    };
    let Ok(result) = serde_json::from_slice::<serde_json::Value>(&delivery.payload) else {
        return false;
    };
    if result
        .get("terminal_status")
        .and_then(serde_json::Value::as_str)
        != Some("completed")
        || result
            .get("verification_done")
            .and_then(serde_json::Value::as_bool)
            != Some(true)
        || !result
            .get("research_observations")
            .and_then(serde_json::Value::as_u64)
            .is_some_and(|count| count > 0)
        || [
            "mutation_done",
            "commit_created",
            "ci_required",
            "ci_failed",
            "release_required",
            "publication_receipt_verified",
        ]
        .iter()
        .any(|key| result.get(*key).and_then(serde_json::Value::as_bool) != Some(false))
    {
        return false;
    }
    let next_attempt = events
        .iter()
        .filter(|event| {
            event.task_id == task_id
                && event.sequence_id > terminal.sequence_id
                && matches!(
                    event.event_type.as_str(),
                    "task.started"
                        | "task.delivery_result"
                        | "task.completed"
                        | "task.failed"
                        | "task.stopped"
                )
        })
        .map(|event| event.sequence_id)
        .min()
        .unwrap_or(i64::MAX);
    let mut finals = events.iter().filter(|event| {
        event.task_id == task_id
            && event.event_type == "task.efficiency.final"
            && event.sequence_id > delivery.sequence_id
            && event.sequence_id < next_attempt
    });
    let Some(final_receipt) = finals.next() else {
        return false;
    };
    if finals.next().is_some() {
        return false;
    }
    let Ok(final_result) = serde_json::from_slice::<serde_json::Value>(&final_receipt.payload)
    else {
        return false;
    };
    final_result
        .get("outcome")
        .and_then(serde_json::Value::as_str)
        == Some("success")
        && final_result.get("terminal_status") == Some(&serde_json::Value::Null)
}

// None is the protocol's regular completion (including older journal events).
fn hive_summary_completion_status(body: &serde_json::Value) -> &'static str {
    match body.get("terminal_status") {
        None | Some(serde_json::Value::Null) => "successful",
        Some(value) => match value.as_str() {
            Some("completed" | "success") => "successful",
            Some("partial") => "partial",
            Some("budget_exhausted") => "budget_exhausted",
            Some("waiting_for_ci") => "waiting_for_ci",
            _ => "unknown",
        },
    }
}

// Summary is a local, bounded projection; never expose raw errors, task
// identifiers, model-written titles or workflow arguments in these rows.
fn hive_summary_failure_row(
    created_at: &str,
    state: &str,
    role: Option<&str>,
    body: &serde_json::Value,
) -> serde_json::Value {
    let timestamp_ms = chrono::DateTime::parse_from_rfc3339(created_at)
        .ok()
        .map(|value| value.timestamp_millis());
    let role = role.filter(|role| {
        matches!(
            *role,
            "researcher"
                | "planner"
                | "architect"
                | "reviewer"
                | "implementer"
                | "tester"
                | "releaser"
                | "worker"
                | "queen"
        )
    });
    // New child.workflow records carry a bounded cause projection; historical
    // child records have state alone. Never infer a cause for those records.
    let cause = body
        .get("failure")
        .filter(|value| value.is_object())
        .unwrap_or(body);
    let recorded = cause.get("error").is_some_and(|value| value.is_string())
        || cause
            .get("error_code")
            .is_some_and(|value| value.is_string());
    let projection = recorded.then(|| crate::conversation_event_log::failure_projection(cause));
    let code = projection
        .as_ref()
        .and_then(|value| value.get("error_code"))
        .and_then(|value| value.as_str())
        .filter(|code| {
            matches!(
                *code,
                "sensitive_data_blocked"
                    | "egress_payload_too_large"
                    | "egress_guardrail_unavailable"
                    | "prompt_strategy_snapshot_unavailable"
                    | "client_blocked"
                    | "timeout"
                    | "permission_denied"
                    | "cancelled"
                    | "tool_iteration_limit"
                    | "hive_project_busy"
                    | "budget_unavailable"
                    | "reroute_approval_declined"
                    | "run_lease_lost"
                    | "checkpoint_persist_failed"
                    | "hive_workspace_unavailable"
                    | "request_source_changed"
                    | "request_source_missing"
                    | "hive_child_result_persist_failed"
                    | "hive_workspace_path_misses"
                    | "git_push_history_diverged"
                    | "git_push_recovery_failed"
                    | "tool_repeated_failures"
                    | "hive_role_not_registered"
                    | "hive_delegation_failed"
                    | "hive_codex_recovery_required"
                    | "hive_codex_storage_error"
                    | "hive_codex_isolation_unavailable"
                    | "hive_codex_invalid_tool_catalog"
                    | "hive_codex_invalid_turn"
                    | "hive_codex_turn_failed"
                    | "hive_codex_turn_interrupted"
                    | "hive_codex_input_limit"
                    | "hive_codex_included_limit_reached"
                    | "hive_codex_limits_unavailable"
                    | "hive_codex_transport_closed"
                    | "hive_codex_protocol_error"
                    | "hive_codex_protocol_frame_limit"
                    | "hive_codex_protocol_capacity"
                    | "hive_codex_protocol_timeout"
                    | "hive_codex_rpc_rejected"
                    | "agent_runtime_failed"
                    | "task_failed"
                    | "provider_auth_rejected"
                    | "provider_quota_exhausted"
                    | "provider_model_not_found"
                    | "provider_context_length_exceeded"
                    | "provider_unsupported_parameter"
                    | "provider_rate_limited"
                    | "provider_request_rejected"
                    | "provider_timeout"
                    | "provider_unreachable"
                    | "provider_unavailable"
                    | "provider_configuration"
                    | "provider_stream"
                    | "provider_transport"
                    | "provider_api"
            )
        });
    let phase = projection
        .as_ref()
        .and_then(|value| value.get("operation"))
        .and_then(|value| value.as_str())
        .filter(|phase| {
            matches!(
                *phase,
                "task.execute"
                    | "hive.admission"
                    | "hive.delegate"
                    | "hive.child.execute"
                    | "hive.child.persist"
                    | "hive.codex.recovery"
                    | "hive.codex.execute"
                    | "model.provenance"
                    | "checkpoint.capture"
                    | "run.heartbeat"
                    | "ollama.download"
                    | "network.request"
            )
        });
    serde_json::json!({
        "timestamp_ms": timestamp_ms,
        "state": state,
        "role": role,
        "error_code": code,
        "phase": phase,
        "http_status": projection.as_ref().and_then(|value| value.get("http_status"))
            .and_then(|value| value.as_u64()).filter(|status| (100..=599).contains(status)),
    })
}

fn hive_summary_latest_failures(
    rows: std::collections::BTreeMap<String, serde_json::Value>,
) -> Vec<serde_json::Value> {
    let mut rows: Vec<_> = rows.into_values().collect();
    rows.sort_by_key(|row| {
        std::cmp::Reverse(
            row.get("timestamp_ms")
                .and_then(|value| value.as_i64())
                .unwrap_or_default(),
        )
    });
    rows.truncate(20);
    rows
}

fn hive_event_body(payload: &[u8]) -> Option<serde_json::Value> {
    let value = serde_json::from_slice::<serde_json::Value>(payload).ok()?;
    if let Some(object) = value.as_object() {
        if let Some(inner @ serde_json::Value::Object(_)) =
            object.values().next().filter(|_| object.len() == 1)
        {
            return Some(inner.clone());
        }
    }
    Some(value)
}

fn hive_event_in_window(created_at: &str, start_ms: i64) -> bool {
    chrono::DateTime::parse_from_rfc3339(created_at)
        .map(|value| value.timestamp_millis() >= start_ms)
        .unwrap_or(false)
}

fn hive_project_task_map(
    events: &[evohime_local_storage::EventRecord],
) -> std::collections::HashMap<String, String> {
    use std::collections::{HashMap, HashSet};
    let mut tasks = HashMap::<String, String>::new();
    let mut ambiguous = HashSet::<String>::new();
    let mut bind = |task: &str, project: &str| {
        if task.is_empty() || project.is_empty() || ambiguous.contains(task) {
            return;
        }
        if tasks.get(task).is_some_and(|known| known != project) {
            tasks.remove(task);
            ambiguous.insert(task.to_owned());
        } else {
            tasks.insert(task.to_owned(), project.to_owned());
        }
    };
    for event in events {
        let Some(body) = hive_event_body(&event.payload) else {
            continue;
        };
        match event.event_type.as_str() {
            "hive.task.scope" => {
                if let Some(project_id) = body.get("project_id").and_then(|v| v.as_str()) {
                    bind(&event.task_id, project_id);
                }
            }
            "child.workflow" => {
                let Some(project_id) = body.get("project_id").and_then(|v| v.as_str()) else {
                    continue;
                };
                bind(&event.task_id, project_id);
                if let Some(parent_id) = body.get("parent_task_id").and_then(|v| v.as_str()) {
                    bind(parent_id, project_id);
                }
                if let Some(child_id) = body.get("child_task_id").and_then(|v| v.as_str()) {
                    bind(child_id, project_id);
                }
            }
            _ => {}
        }
    }
    tasks
}

fn is_hive_file_write_tool(tool: &str) -> bool {
    matches!(
        tool,
        "write" | "write_file" | "edit" | "apply_patch" | "eva_workspace_write_file"
    ) || tool.ends_with(".write_file")
}

fn is_hive_command_tool(tool: &str) -> bool {
    matches!(
        tool,
        "bash" | "shell" | "powershell" | "cmd" | "terminal_execute" | "eva_workspace_run_command"
    )
}

fn is_hive_read_tool(tool: &str) -> bool {
    tool == "read"
        || tool == "eva_workspace_read_file"
        || tool == "list_dir"
        || tool == "glob"
        || tool == "grep"
        || tool == "git_status"
        || tool == "git_diff"
        || tool.starts_with("search")
}

fn hive_tool_target_path(body: &serde_json::Value) -> Option<String> {
    let arguments = body.get("arguments")?;
    let parsed = match arguments {
        serde_json::Value::String(text) => serde_json::from_str::<serde_json::Value>(text).ok()?,
        value => value.clone(),
    };
    let path = ["path", "file_path", "file", "relative_path"]
        .iter()
        .find_map(|key| parsed.get(*key).and_then(|value| value.as_str()))?;
    let normalized = path.trim().replace('\\', "/");
    if normalized.is_empty() || normalized.len() > 1024 {
        return None;
    }
    Some(normalized)
}

fn unavailable_observation_status_payload() -> Result<Vec<u8>, serde_json::Error> {
    let (rate_limits, rate_limit_details) =
        evohime_model_gateway::rate_limit_signal::active_rate_limit_observations();
    serde_json::to_vec(&serde_json::json!({
        "schema_version": 1,
        "owner": "hive_observation",
        "status": "unavailable",
        "enabled": false,
        "next_wake_at_ms": null,
        "rate_limits": rate_limits,
        "rate_limit_details": rate_limit_details,
        "rate_limits_source": "model_aggregate_hint",
        "provider_limit_windows": evohime_model_gateway::limit_windows::snapshot(),
    }))
}

// Configured upper bounds, not actual free slots or provider quota. The Core
// owns the direct adapter and must not infer these from a daemon's event counts.
fn core_codex_batch_limit(settings: &crate::hive_settings::HiveSettings) -> Option<u16> {
    (settings.hive_execution_backend == crate::hive_settings::HiveExecutionBackend::CodexCli)
        .then_some(crate::hive_codex_session::MAX_BATCH_ASSIGNMENTS as u16)
}

fn set_core_batch_limit(
    limits: &mut crate::hive_state::HiveLimits,
    settings: &crate::hive_settings::HiveSettings,
) {
    limits.codex_cli_batch_limit = core_codex_batch_limit(settings);
    limits.codex_cli_batch_limit_reason = limits
        .codex_cli_batch_limit
        .map(|_| crate::hive_state::HiveCodexBatchLimitReason::Adapter);
}

fn core_direct_batch_ceiling(
    settings: &crate::hive_settings::HiveSettings,
    project_id: &str,
) -> u16 {
    settings
        .effective_project_parallel_limit_for_backend(
            settings.hive_execution_backend,
            Some(project_id),
        )
        .min(settings.effective_worker_ceiling())
        .min(crate::hive_settings::MAX_SUBAGENT_HARD_LIMIT)
        .min(
            core_codex_batch_limit(settings)
                .map(u32::from)
                .unwrap_or(u32::MAX),
        ) as u16
}

#[cfg(test)]
mod hive_task_projection_tests {
    use super::{
        hive_summary_completion_status, hive_summary_failure_row, hive_summary_latest_failures,
        hive_task_is_same_or_child,
    };

    #[test]
    fn current_task_projection_uses_exact_scope_and_receipts_without_plan_denominator() {
        use evohime_local_storage::EventRecord;
        let mut records = Vec::new();
        let mut row = |task: &str, kind: &str, body: serde_json::Value| {
            records.push(EventRecord {
                sequence_id: records.len() as i64 + 1,
                task_id: task.to_owned(),
                event_type: kind.to_owned(),
                payload: serde_json::to_vec(&body).unwrap(),
                created_at: "2026-12-26T10:00:00Z".into(),
            });
        };
        row(
            "old",
            "hive.task.scope",
            serde_json::json!({"project_id":"p"}),
        );
        row(
            "old",
            "task.started",
            serde_json::json!({"prompt":"private prompt"}),
        );
        row(
            "old",
            "task.completed",
            serde_json::json!({"terminal_status":"budget_exhausted"}),
        );
        row(
            "active",
            "hive.task.scope",
            serde_json::json!({"project_id":"p"}),
        );
        row(
            "active",
            "task.started",
            serde_json::json!({"prompt":"private task"}),
        );
        row(
            "other",
            "hive.task.scope",
            serde_json::json!({"project_id":"q"}),
        );
        row(
            "other",
            "task.completed",
            serde_json::json!({"terminal_status":"completed"}),
        );
        for n in 0..5 {
            row(
                "active",
                "child.workflow",
                serde_json::json!({
                    "project_id":"p", "parent_task_id":"active", "child_task_id":format!("active:role-researcher-12345678-1234-1234-1234-{n:012}"),
                    "receipt_source":"core.hive_delegate.v1",
                    "role":"researcher", "display_name":"private title", "state":"running"
                }),
            );
        }
        for n in 0..2 {
            row(
                "active",
                "child.workflow",
                serde_json::json!({
                    "project_id":"p", "parent_task_id":"active", "child_task_id":format!("active:role-researcher-12345678-1234-1234-1234-{n:012}"),
                    "receipt_source":"core.hive_delegate.v1",
                    "role":"researcher", "display_name":"private title", "state":"accepted"
                }),
            );
        }
        row(
            "other",
            "child.workflow",
            serde_json::json!({
                "project_id":"q", "parent_task_id":"other", "child_task_id":"foreign",
                "role":"researcher", "state":"accepted"
            }),
        );
        row(
            "active",
            "child.workflow",
            serde_json::json!({
                "project_id":"p", "parent_task_id":"child-0", "child_task_id":"nested",
                "role":"worker", "state":"running"
            }),
        );
        let active = vec!["active".to_owned()];
        let snapshot = super::hive_task_runs_projection(
            &records,
            "p",
            Some(&active),
            false,
            1_800_000_000_000,
        );
        let runs = snapshot["runs"].as_array().unwrap();
        assert_eq!(runs.len(), 2);
        assert_eq!(runs[0]["id"], "active");
        assert_eq!(runs[0]["status"], "running");
        assert_eq!(runs[0]["plan_complete"], false);
        let children = runs[0]["children"].as_array().unwrap();
        assert_eq!(children.len(), 5);
        assert_eq!(
            children
                .iter()
                .filter(|row| row["status"] == "accepted")
                .count(),
            2
        );
        assert_eq!(runs[1]["status"], "budget_exhausted");
        assert!(!snapshot.to_string().contains("private"));
        assert!(!snapshot.to_string().contains("foreign"));
        assert!(!snapshot.to_string().contains("nested"));
        let unavailable =
            super::hive_task_runs_projection(&records, "p", None, true, 1_800_000_000_000);
        assert_eq!(unavailable["live_available"], false);
        assert_eq!(unavailable["truncated"], true);
        let unfinished = unavailable["runs"]
            .as_array()
            .unwrap()
            .iter()
            .find(|row| row["id"] == "active")
            .unwrap();
        assert_eq!(unfinished["status"], "unknown");

        // Historical forged acceptance must not count. A daemon abort may
        // close a known running receipt, not overwrite a verified acceptance.
        let mut add = |body: serde_json::Value| {
            records.push(EventRecord {
                sequence_id: records.len() as i64 + 1,
                task_id: "active".into(),
                event_type: "child.workflow".into(),
                payload: serde_json::to_vec(&body).unwrap(),
                created_at: "2026-12-26T10:01:00Z".into(),
            });
        };
        add(
            serde_json::json!({"project_id":"p","parent_task_id":"active","child_task_id":"legacy-forged","state":"accepted"}),
        );
        add(
            serde_json::json!({"project_id":"p","parent_task_id":"active","child_task_id":"active:role-researcher-12345678-1234-1234-1234-000000000000","state":"aborted"}),
        );
        add(
            serde_json::json!({"project_id":"p","parent_task_id":"active","child_task_id":"active:role-researcher-12345678-1234-1234-1234-000000000002","state":"aborted"}),
        );
        add(
            serde_json::json!({"parent_task_id":"active","child_task_id":"typed-child","state":"accepted","receipt_source":"core.child_projection.v1"}),
        );
        let hardened = super::hive_task_runs_projection(
            &records,
            "p",
            Some(&active),
            false,
            1_800_000_000_000,
        );
        let rows = hardened["runs"][0]["children"].as_array().unwrap();
        let state = |id: &str| {
            rows.iter().find(|row| row["id"] == id).unwrap()["status"]
                .as_str()
                .unwrap()
        };
        assert_eq!(state("legacy-forged"), "unknown");
        assert_eq!(
            rows.iter()
                .find(|row| row["id"] == "legacy-forged")
                .unwrap()["receipt_verified"],
            false
        );
        assert_eq!(
            state("active:role-researcher-12345678-1234-1234-1234-000000000000"),
            "accepted"
        );
        assert_eq!(
            state("active:role-researcher-12345678-1234-1234-1234-000000000002"),
            "stopped"
        );
        assert_eq!(state("typed-child"), "accepted");
    }

    #[test]
    fn current_task_projection_preserves_waiting_ci_until_real_terminal_event() {
        use evohime_local_storage::EventRecord;
        let mut records = vec![
            EventRecord {
                sequence_id: 1,
                task_id: "task".into(),
                event_type: "hive.task.scope".into(),
                payload: serde_json::to_vec(&serde_json::json!({"project_id":"p"})).unwrap(),
                created_at: "2026-12-26T10:00:00Z".into(),
            },
            EventRecord {
                sequence_id: 2,
                task_id: "task".into(),
                event_type: "task.completed".into(),
                payload: serde_json::to_vec(
                    &serde_json::json!({"terminal_status":"waiting_for_ci"}),
                )
                .unwrap(),
                created_at: "2026-12-26T10:01:00Z".into(),
            },
        ];
        let project = |records: &[EventRecord]| {
            super::hive_task_runs_projection(records, "p", None, false, 1_800_000_000_000)
        };
        assert_eq!(project(&records)["runs"][0]["status"], "waiting_for_ci");
        records.push(EventRecord {
            sequence_id: 3,
            task_id: "task".into(),
            event_type: "task.completed".into(),
            payload: serde_json::to_vec(&serde_json::json!({"terminal_status":"completed"}))
                .unwrap(),
            created_at: "2026-12-26T10:02:00Z".into(),
        });
        assert_eq!(project(&records)["runs"][0]["status"], "successful");
    }

    #[test]
    fn current_task_projection_requires_matching_survey_receipts_for_implicit_completion() {
        use evohime_local_storage::EventRecord;
        let survey = "eva-pulse-survey-1";
        let record =
            |sequence_id: i64, task: &str, kind: &str, body: serde_json::Value| EventRecord {
                sequence_id,
                task_id: task.to_owned(),
                event_type: kind.to_owned(),
                payload: serde_json::to_vec(&body).unwrap(),
                created_at: "2026-12-29T09:58:14Z".into(),
            };
        let delivery = serde_json::json!({
            "terminal_status": "completed", "verification_done": true,
            "research_observations": 27, "mutation_done": false, "commit_created": false,
            "ci_required": false, "ci_failed": false, "release_required": false,
            "publication_receipt_verified": false
        });
        let terminal = serde_json::json!({
            "TaskCompleted": {
                "task_id": survey, "terminal_status": null, "final_message": "private answer"
            }
        });
        let efficiency = serde_json::json!({"outcome": "success", "terminal_status": null});
        let records = vec![
            record(
                1,
                survey,
                "hive.survey.workspace_basis",
                serde_json::json!({
                    "project_id": "p", "root": "private root", "base_commit": "a".repeat(40),
                    "worktree_id": "survey-worktree"
                }),
            ),
            record(
                2,
                survey,
                "hive.task.scope",
                serde_json::json!({"project_id": "p"}),
            ),
            record(
                3,
                survey,
                "task.started",
                serde_json::json!({"prompt": "private goal"}),
            ),
            record(4, survey, "task.delivery_result", delivery.clone()),
            record(5, survey, "task.completed", terminal.clone()),
            record(6, survey, "task.efficiency.final", efficiency.clone()),
        ];
        let project = |records: &[EventRecord]| {
            super::hive_task_runs_projection(records, "p", None, false, 1_800_000_000_000)
        };
        let assert_status = |records: &[EventRecord], expected: &str| {
            assert_eq!(project(records)["runs"][0]["status"], expected);
        };
        let snapshot = project(&records);
        assert_eq!(snapshot["runs"][0]["status"], "successful");
        assert_eq!(snapshot["runs"][0]["plan_complete"], false);
        assert!(!snapshot.to_string().contains("private"));
        // Completion can be emitted after the efficiency receipt by the coordinator.
        let mut reordered = records.clone();
        reordered[4].sequence_id = 6;
        reordered[5].sequence_id = 5;
        reordered.sort_by_key(|event| event.sequence_id);
        assert_status(&reordered, "successful");

        for index in [0, 2, 3, 5] {
            let mut missing = records.clone();
            missing.remove(index);
            assert_status(&missing, "completed_unverified");
        }
        let mut mismatched_basis = records.clone();
        mismatched_basis[0].payload = serde_json::to_vec(&serde_json::json!({
            "project_id": "other", "root": "private root", "base_commit": "a".repeat(40), "worktree_id": "survey"
        })).unwrap();
        assert_status(&mismatched_basis, "completed_unverified");
        let mut foreign_receipt = records.clone();
        foreign_receipt[3].task_id = "ordinary-api-task".into();
        assert_status(&foreign_receipt, "completed_unverified");
        let mut unverified_delivery = records.clone();
        let mut invalid_delivery = delivery.clone();
        invalid_delivery["verification_done"] = serde_json::json!(false);
        unverified_delivery[3].payload = serde_json::to_vec(&invalid_delivery).unwrap();
        assert_status(&unverified_delivery, "completed_unverified");
        let mut needs_ci = records.clone();
        let mut invalid_delivery = delivery.clone();
        invalid_delivery["ci_required"] = serde_json::json!(true);
        needs_ci[3].payload = serde_json::to_vec(&invalid_delivery).unwrap();
        assert_status(&needs_ci, "completed_unverified");
        let mut bad_efficiency = records.clone();
        bad_efficiency[5].payload = serde_json::to_vec(&serde_json::json!({
            "outcome": "failure", "terminal_status": null
        }))
        .unwrap();
        assert_status(&bad_efficiency, "completed_unverified");
        let mut forged = records.clone();
        forged[4].payload = serde_json::to_vec(&serde_json::json!({
            "TaskCompleted": { "task_id": "ordinary-api-task", "terminal_status": null,
                "final_message": "survey_blueprint_valid=true, attestation=complete"}
        }))
        .unwrap();
        assert_status(&forged, "completed_unverified");
        let mut absent_status = records.clone();
        absent_status[4].payload = serde_json::to_vec(&serde_json::json!({
            "TaskCompleted": { "task_id": survey, "final_message": "survey_blueprint_valid=true"}
        }))
        .unwrap();
        assert_status(&absent_status, "completed_unverified");
        let mut partial = records.clone();
        partial[4].payload = serde_json::to_vec(&serde_json::json!({
            "TaskCompleted": { "task_id": survey, "terminal_status": "partial", "final_message": "checked"}
        })).unwrap();
        assert_status(&partial, "partial");
        let mut ordinary = records.clone();
        for entry in &mut ordinary {
            entry.task_id = "ordinary-api-task".into();
        }
        ordinary[4].payload = serde_json::to_vec(&serde_json::json!({
            "TaskCompleted": { "task_id": "ordinary-api-task", "terminal_status": null,
                "final_message": "completed"}
        }))
        .unwrap();
        assert_status(&ordinary, "completed_unverified");
        let mut new_attempt = records.clone();
        new_attempt.push(record(7, survey, "task.started", serde_json::json!({})));
        new_attempt.push(record(8, survey, "task.completed", terminal));
        assert_status(&new_attempt, "completed_unverified");
    }

    #[test]
    fn completion_breakdown_uses_typed_status_not_answer_text() {
        let cases = [
            (
                serde_json::json!({"terminal_status": null, "final_message":"partial"}),
                "successful",
            ),
            (serde_json::json!({"terminal_status": "partial"}), "partial"),
            (
                serde_json::json!({"terminal_status": "budget_exhausted"}),
                "budget_exhausted",
            ),
            (
                serde_json::json!({"terminal_status": "waiting_for_ci"}),
                "waiting_for_ci",
            ),
            (
                serde_json::json!({"terminal_status": "unexpected"}),
                "unknown",
            ),
            (serde_json::json!({"final_message":"done"}), "successful"),
        ];
        for (body, expected) in cases {
            assert_eq!(hive_summary_completion_status(&body), expected);
        }
    }

    #[test]
    fn summary_failure_projection_omits_raw_text_and_untrusted_tokens() {
        let row = hive_summary_failure_row(
            "2026-12-25T10:00:00Z",
            "failed",
            Some("private-agent-name"),
            &serde_json::json!({
                "error": "permission denied for C:/private/project",
                "display_name": "private-agent-name",
                "operation": "private-operation",
            }),
        );
        assert_eq!(row["error_code"], "permission_denied");
        assert!(row["phase"].is_null());
        assert!(row["role"].is_null());
        assert!(!row.to_string().contains("private"));
        let historical = hive_summary_failure_row(
            "2026-12-25T10:00:00Z",
            "timed_out",
            Some("researcher"),
            &serde_json::json!({"state": "timed_out"}),
        );
        assert_eq!(historical["role"], "researcher");
        assert!(historical["error_code"].is_null());

        let recorded = hive_summary_failure_row(
            "2026-12-25T10:00:00Z",
            "failed",
            Some("researcher"),
            &serde_json::json!({
                "failure": {
                    "error_code": "provider_quota_exhausted",
                    "operation": "task.execute",
                    "http_status": 402
                },
                "display_name": "private-model-title"
            }),
        );
        assert_eq!(recorded["error_code"], "provider_quota_exhausted");
        assert_eq!(recorded["http_status"], 402);
        assert!(!recorded.to_string().contains("private-model-title"));
        let recovery = hive_summary_failure_row(
            "2026-12-25T10:00:00Z",
            "failed",
            Some("researcher"),
            &serde_json::json!({
                "failure": {
                    "error_code": "hive_codex_recovery_required",
                    "operation": "hive.codex.recovery"
                }
            }),
        );
        assert_eq!(recovery["error_code"], "hive_codex_recovery_required");
        assert_eq!(recovery["phase"], "hive.codex.recovery");
    }

    #[test]
    fn summary_failure_history_is_newest_first_and_bounded() {
        let rows = (0..25)
            .map(|i| (i.to_string(), serde_json::json!({"timestamp_ms": i})))
            .collect();
        let latest = hive_summary_latest_failures(rows);
        assert_eq!(latest.len(), 20);
        assert_eq!(latest[0]["timestamp_ms"], 24);
        assert_eq!(latest[19]["timestamp_ms"], 5);
    }

    #[test]
    fn terminal_parent_matches_nested_roles_only() {
        assert!(hive_task_is_same_or_child("pulse", "pulse"));
        assert!(hive_task_is_same_or_child("pulse:role-a:role-b", "pulse"));
        assert!(!hive_task_is_same_or_child("pulse-other:role-a", "pulse"));
        assert!(!hive_task_is_same_or_child("pulse", "pulse:role-a"));
    }
}
