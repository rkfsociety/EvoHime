use super::*;
use evohime_desktop_ipc::MAX_FRAME_BYTES;

/// Includes route IDs only, never provider credentials, so account snapshots may
/// be attributed to the requested named key without guessing from the event order.
fn literouter_account_response(
    keys: &[String],
    requested_route: &str,
    route: Option<&str>,
    credential_binding: Option<&str>,
    cached_only: bool,
    result: Result<evohime_model_gateway::literouter_account::AccountSnapshot, String>,
) -> serde_json::Value {
    match result {
        Ok(snapshot) => {
            serde_json::json!({"keys": keys, "requested_route": requested_route, "route": route, "credential_binding": credential_binding, "cached_only": cached_only, "snapshot": snapshot})
        }
        Err(error) => {
            serde_json::json!({"keys": keys, "requested_route": requested_route, "route": route, "credential_binding": credential_binding, "cached_only": cached_only, "error": error})
        }
    }
}

/// Filters catalogs using the explicit `:free` suffix for LiteRouter and UnoRouter.
fn filter_catalog_entries_by_tier(
    provider: evohime_model_gateway::providers::ProviderKind,
    profile: Option<evohime_model_gateway::ProviderProfileId>,
    mode: &str,
    entries: Vec<evohime_model_gateway::ModelCatalogEntry>,
) -> Vec<evohime_model_gateway::ModelCatalogEntry> {
    if provider != evohime_model_gateway::providers::ProviderKind::LiteRouter
        && profile != Some(evohime_model_gateway::ProviderProfileId::UnoRouter)
    {
        return entries;
    }
    entries
        .into_iter()
        .filter(|entry| {
            if mode == "free" {
                entry.id.ends_with(":free")
            } else {
                !entry.id.ends_with(":free")
            }
        })
        .collect()
}

/// Parses an optional `profile[:tier]` selector for Hive model catalog requests.
///
/// When `tier` is omitted, the tier is inferred from the currently configured
/// Hive model (if it does not end with `:free`, `"paid"`, otherwise `"free"`).
fn parse_hive_catalog_profile_and_tier<'a>(
    raw_requested: &'a str,
    stored_profile: Option<&'a str>,
    stored_model: Option<&str>,
) -> (Option<&'a str>, &'static str) {
    let trimmed = raw_requested.trim();
    let (requested_profile_part, requested_tier_part) = match trimmed.split_once(':') {
        Some((prof, tier)) => (prof.trim(), Some(tier.trim())),
        None => (trimmed, None),
    };
    let profile = if !requested_profile_part.is_empty() {
        Some(requested_profile_part)
    } else {
        stored_profile
    }
    .map(str::trim)
    .filter(|value| !value.is_empty());
    let tier_mode = match requested_tier_part {
        Some(tier) if tier.eq_ignore_ascii_case("paid") => "paid",
        Some(tier) if tier.eq_ignore_ascii_case("free") => "free",
        _ => {
            let configured_model = stored_model.map(str::trim).filter(|m| !m.is_empty());
            if configured_model.is_some_and(|m| !m.ends_with(":free")) {
                "paid"
            } else {
                "free"
            }
        }
    };
    (profile, tier_mode)
}

fn safe_model_catalog_error_code(
    error: &evohime_model_gateway::providers::ProviderError,
) -> &'static str {
    match error {
        evohime_model_gateway::providers::ProviderError::Config(_) => {
            "provider_configuration_error"
        }
        evohime_model_gateway::providers::ProviderError::Http(message) => {
            let message = message.to_ascii_lowercase();
            if message.contains("timeout") || message.contains("timed out") {
                "provider_timeout"
            } else {
                "provider_transport_error"
            }
        }
        evohime_model_gateway::providers::ProviderError::Api(message) => {
            let message = message.to_ascii_lowercase();
            if message.contains("404")
                || message.contains("model not found")
                || message.contains("model_not_found")
            {
                "catalog_model_not_found"
            } else if message.contains("401") || message.contains("403") {
                "provider_configuration_error"
            } else if message.contains("too many") {
                "catalog_too_many_entries"
            } else if message.contains("http 429") || message.contains("http 5") {
                "provider_transport_error"
            } else if message.contains("size limit") || message.contains("exceeds size") {
                "catalog_response_too_large"
            } else {
                "catalog_response_invalid"
            }
        }
        evohime_model_gateway::providers::ProviderError::ApiWithDiagnostics { .. } => {
            match error.failure_code() {
                "provider_model_not_found" => "catalog_model_not_found",
                "provider_timeout" => "provider_timeout",
                "provider_auth_rejected" | "provider_configuration" => {
                    "provider_configuration_error"
                }
                "provider_rate_limited"
                | "provider_quota_exhausted"
                | "provider_unavailable"
                | "provider_unreachable"
                | "provider_transport" => "provider_transport_error",
                _ => "catalog_response_invalid",
            }
        }
        evohime_model_gateway::providers::ProviderError::Stream(_) => "catalog_stream_error",
        evohime_model_gateway::providers::ProviderError::ImagePreflightRejected => {
            "catalog_preflight_rejected"
        }
        evohime_model_gateway::providers::ProviderError::ImageCapabilityStale => {
            "catalog_capability_stale"
        }
        evohime_model_gateway::providers::ProviderError::AllModelsExhausted => {
            "provider_all_models_exhausted"
        }
    }
}

impl IpcBridge {
    pub(super) async fn dispatch_model_and_protocol<W: AsyncWrite + Unpin>(
        &self,
        writer: &mut W,
        _request_id: String,
        _client_id: String,
        _command_hash: String,
        command: Option<generated::command_envelope::Command>,
        stale_generation: bool,
    ) -> Result<(), IpcBridgeError> {
        match command {
            Some(generated::command_envelope::Command::ResyncRequest(request)) => {
                evohime_desktop_ipc::validate_resync_request(&request)
                    .map_err(|error| FrameError::Io(error.to_string()))?;
                if stale_generation {
                    let latest = self.latest_sequence().await;
                    let gap = self.replay_gap_envelope(
                        request.after_sequence,
                        None,
                        latest,
                        REPLAY_GAP_REASON_STALE_GENERATION,
                    );
                    transport::write_frame(writer, &gap.encode_to_vec()).await?;
                }
                let limit = if request.max_events == 0 {
                    evohime_desktop_ipc::DEFAULT_RESYNC_MAX_EVENTS
                } else {
                    request.max_events
                } as usize;
                let batch = self
                    .journal
                    .replay_bounded(request.after_sequence as i64, limit)
                    .await
                    .map_err(|error| FrameError::Io(error.to_string()))?;
                let last_sequence = batch
                    .events
                    .last()
                    .map(|record| record.sequence_id as u64)
                    .unwrap_or(request.after_sequence);
                if batch.gap_detected {
                    let latest = self.latest_sequence().await;
                    let gap = self.replay_gap_envelope(
                        request.after_sequence,
                        batch.first_available_sequence.map(|value| value as u64),
                        latest,
                        REPLAY_GAP_REASON_SEQUENCE_RETENTION_EXCEEDED,
                    );
                    transport::write_frame(writer, &gap.encode_to_vec()).await?;
                }
                // Снапшот, не влезающий в кадр IPC, раньше обрывал соединение с
                // оболочкой: она навсегда оставалась без состояния и рисовала
                // «нет связи». Теперь превышение лимита деградирует до
                // поштучной отправки тех же событий.
                let snapshot = if request.include_full_snapshot {
                    // Serialize borrowed fields directly: a JSON Value per payload
                    // byte is unnecessarily expensive for large replay batches.
                    #[derive(serde::Serialize)]
                    struct SnapshotEvent<'a, T: serde::Serialize> {
                        sequence_id: i64,
                        task_id: &'a T,
                        event_type: &'a str,
                        payload: &'a [u8],
                        created_at: serde_json::Value,
                    }
                    #[derive(serde::Serialize)]
                    struct Snapshot<'a, T: serde::Serialize> {
                        schema_version: u32,
                        core_instance_id: &'a str,
                        session_epoch: u64,
                        snapshot_sequence_id: u64,
                        after_sequence: u64,
                        actions: Vec<serde_json::Value>,
                        events: Vec<SnapshotEvent<'a, T>>,
                    }
                    let snapshot_json = serde_json::to_vec(&Snapshot {
                        schema_version: 1,
                        core_instance_id: &self.core_instance_id,
                        session_epoch: self.session_epoch,
                        snapshot_sequence_id: last_sequence,
                        after_sequence: request.after_sequence,
                        actions: typed_snapshot_actions(&batch.events),
                        events: batch
                            .events
                            .iter()
                            .map(|record| SnapshotEvent {
                                sequence_id: record.sequence_id,
                                task_id: &record.task_id,
                                event_type: &record.event_type,
                                payload: &record.payload,
                                created_at: serde_json::json!(record.created_at),
                            })
                            .collect(),
                    })
                    .map_err(|error| FrameError::Io(error.to_string()))?;
                    let candidate = generated::FullSnapshot {
                        sequence_id: last_sequence,
                        snapshot_json,
                    };
                    match evohime_desktop_ipc::validate_full_snapshot(&candidate) {
                        Ok(()) => Some(candidate),
                        Err(error) => {
                            tracing::warn!(
                                event = "ipc.snapshot_oversized",
                                error = %error,
                                events = batch.events.len(),
                                snapshot_bytes = candidate.snapshot_json.len(),
                                "снапшот не влез в кадр, переходим на поштучную отправку"
                            );
                            let payload = serde_json::to_vec(&serde_json::json!({
                                "after_sequence": request.after_sequence,
                                "last_sequence": last_sequence,
                                "events": batch.events.len(),
                                "snapshot_bytes": candidate.snapshot_json.len(),
                                "reason": "snapshot_too_large",
                            }))
                            .map_err(|error| FrameError::Io(error.to_string()))?;
                            self.write_response(writer, "replay.snapshot_skipped", payload)
                                .await?;
                            None
                        }
                    }
                } else {
                    None
                };
                if let Some(snapshot) = snapshot {
                    let event = generated::EventEnvelope {
                        protocol: Some(protocol()),
                        sequence_id: last_sequence,
                        task_id: String::new(),
                        event_type: "replay.full_snapshot".into(),
                        payload: Vec::new(),
                        core_instance_id: self.core_instance_id.clone(),
                        session_epoch: self.session_epoch,
                        event: Some(generated::event_envelope::Event::FullSnapshot(snapshot)),
                    };
                    transport::write_frame(writer, &event.encode_to_vec()).await?;
                } else {
                    for record in batch.events {
                        let event = generated::EventEnvelope {
                            protocol: Some(protocol()),
                            sequence_id: record.sequence_id as u64,
                            task_id: record.task_id,
                            event_type: record.event_type,
                            payload: record.payload,
                            core_instance_id: self.core_instance_id.clone(),
                            session_epoch: self.session_epoch,
                            event: None,
                        };
                        transport::write_frame(writer, &event.encode_to_vec()).await?;
                    }
                }
                // Каждый resync отдаёт не больше `limit` событий за раз. Без
                // этого флага оболочка узнавала об оставшемся хвосте истории
                // только по случайному разрыву sequence в живом потоке — и
                // гонялась за ним кругами, так и не догоняя (план про «нет
                // связи», возникавшую после больших сессий).
                let latest_after_batch = self.latest_sequence().await;
                let end_payload = serde_json::to_vec(&serde_json::json!({
                    "more_available": last_sequence < latest_after_batch,
                    "latest_sequence": latest_after_batch,
                }))
                .map_err(|error| FrameError::Io(error.to_string()))?;
                let end = generated::EventEnvelope {
                    protocol: Some(protocol()),
                    sequence_id: last_sequence,
                    task_id: String::new(),
                    event_type: "resync.end".into(),
                    payload: end_payload,
                    core_instance_id: self.core_instance_id.clone(),
                    session_epoch: self.session_epoch,
                    event: None,
                };
                transport::write_frame(writer, &end.encode_to_vec()).await?;
            }
            Some(generated::command_envelope::Command::ReplayEvents(replay)) => {
                if stale_generation {
                    let latest = self.latest_sequence().await;
                    let gap = self.replay_gap_envelope(
                        replay.after_sequence,
                        None,
                        latest,
                        REPLAY_GAP_REASON_STALE_GENERATION,
                    );
                    transport::write_frame(writer, &gap.encode_to_vec()).await?;
                }
                let batch = self
                    .journal
                    .replay_bounded(replay.after_sequence as i64, 1_000)
                    .await
                    .map_err(|error| FrameError::Io(error.to_string()))?;
                let mut last_sequence = batch.last_sequence as u64;
                if batch.gap_detected {
                    let latest = self.latest_sequence().await;
                    let gap = self.replay_gap_envelope(
                        replay.after_sequence,
                        batch.first_available_sequence.map(|value| value as u64),
                        latest,
                        REPLAY_GAP_REASON_SEQUENCE_RETENTION_EXCEEDED,
                    );
                    transport::write_frame(writer, &gap.encode_to_vec()).await?;
                }
                for record in batch.events {
                    last_sequence = record.sequence_id as u64;
                    let event = generated::EventEnvelope {
                        protocol: Some(protocol()),
                        sequence_id: record.sequence_id as u64,
                        task_id: record.task_id,
                        event_type: record.event_type,
                        payload: record.payload,
                        core_instance_id: self.core_instance_id.clone(),
                        session_epoch: self.session_epoch,
                        event: None,
                    };
                    transport::write_frame(writer, &event.encode_to_vec()).await?;
                }
                let end = generated::EventEnvelope {
                    protocol: Some(protocol()),
                    sequence_id: last_sequence,
                    task_id: String::new(),
                    event_type: "replay.end".into(),
                    payload: Vec::new(),
                    core_instance_id: self.core_instance_id.clone(),
                    session_epoch: self.session_epoch,
                    event: None,
                };
                transport::write_frame(writer, &end.encode_to_vec()).await?;
            }
            Some(generated::command_envelope::Command::SelectModel(request)) => {
                // Bounded: a model identifier is a short single-line token.
                let model = request.model.trim();
                if model.len() > 128 || model.contains(char::is_whitespace) {
                    self.write_response(
                        writer,
                        "model.select.rejected",
                        serde_json::to_vec(&serde_json::json!({ "reason": "invalid_model" }))
                            .unwrap_or_default(),
                    )
                    .await?;
                    return Ok(());
                }
                let Some(gateway_config) = self.gateway_config_snapshot() else {
                    self.write_response(
                        writer,
                        "model.select.rejected",
                        serde_json::to_vec(
                            &serde_json::json!({ "reason": "provider_not_configured" }),
                        )
                        .unwrap_or_default(),
                    )
                    .await?;
                    return Ok(());
                };
                let Some(route) = gateway_config.routes.get(&gateway_config.default_route) else {
                    self.write_response(
                        writer,
                        "model.select.rejected",
                        serde_json::to_vec(
                            &serde_json::json!({ "reason": "provider_not_configured" }),
                        )
                        .unwrap_or_default(),
                    )
                    .await?;
                    return Ok(());
                };
                let available = match evohime_model_gateway::fetch_model_catalog(route).await {
                    Ok(entries) => entries,
                    Err(error) => {
                        // A provider failure while validating a selection is a
                        // command outcome, not a transport failure: closing the
                        // connection here made the shell reconnect, retry the
                        // same selection and loop forever.
                        let reason = safe_model_catalog_error_code(&error);
                        self.write_response(
                            writer,
                            "model.select.rejected",
                            serde_json::to_vec(&serde_json::json!({ "reason": reason }))
                                .unwrap_or_default(),
                        )
                        .await?;
                        return Ok(());
                    }
                };
                if !available.iter().any(|entry| entry.id == model) {
                    self.write_response(
                        writer,
                        "model.select.rejected",
                        serde_json::to_vec(
                            &serde_json::json!({ "reason": "model_not_returned_by_provider" }),
                        )
                        .unwrap_or_default(),
                    )
                    .await?;
                    return Ok(());
                }
                self.selected_model.set(model);
                let payload = match serde_json::to_vec(&self.current_model_config()) {
                    Ok(payload) => payload,
                    Err(error) => {
                        tracing::warn!(%error, "model config serialization failed");
                        b"null".to_vec()
                    }
                };
                self.write_response(writer, "model.config", payload).await?;
            }
            Some(generated::command_envelope::Command::ModelConfig(_)) => {
                let payload = match serde_json::to_vec(&self.current_model_config()) {
                    Ok(payload) => payload,
                    Err(error) => {
                        tracing::warn!(%error, "model config serialization failed");
                        b"null".to_vec()
                    }
                };
                let event = generated::EventEnvelope {
                    protocol: Some(protocol()),
                    sequence_id: 0,
                    task_id: String::new(),
                    event_type: "model.config".into(),
                    payload,
                    core_instance_id: self.core_instance_id.clone(),
                    session_epoch: self.session_epoch,
                    event: None,
                };
                transport::write_frame(writer, &event.encode_to_vec()).await?;
            }
            Some(generated::command_envelope::Command::ModelCatalog(request)) => {
                if request.mode == "literouter_account"
                    || request.mode == "literouter_account_cached"
                    || request.mode == "literouter_account_refresh"
                {
                    let mut keys = Vec::new();
                    let mut selected = None;
                    if let Some(config) = self.gateway_config_snapshot() {
                        let mut routes: Vec<_> = config
                            .routes
                            .iter()
                            .filter(|(_, route)| {
                                route.provider
                                    == evohime_model_gateway::providers::ProviderKind::LiteRouter
                                    && !route.literouter.api_key.is_empty()
                                    && route.literouter.base_url.trim_end_matches('/')
                                        == "https://api.literouter.com/v1"
                            })
                            .collect();
                        routes.sort_by_key(|(id, _)| *id);
                        for (id, route) in routes {
                            keys.push(id.clone());
                            if id == &request.model_id
                                || (request.model_id.is_empty() && id == &config.default_route)
                            {
                                selected = Some((
                                    id.clone(),
                                    route.provider_credential_binding.clone(),
                                    route.literouter.clone(),
                                ));
                            }
                        }
                    }
                    if selected.is_none() && request.model_id.is_empty() {
                        selected = self.gateway_config_snapshot().and_then(|config| {
                            let route = resolve_catalog_route(&config, Some("literouter"), None)?;
                            let (id, _) = config
                                .routes
                                .iter()
                                .find(|(_, candidate)| std::ptr::eq(*candidate, route))?;
                            Some((
                                id.clone(),
                                route.provider_credential_binding.clone(),
                                route.literouter.clone(),
                            ))
                        });
                    }
                    let (route, credential_binding, result) = match selected {
                        Some((route, credential_binding, config)) => {
                            let result = if request.mode == "literouter_account_cached" {
                                evohime_model_gateway::literouter_account::cached_account_snapshot(
                                    &config,
                                )
                            } else if request.mode == "literouter_account_refresh" {
                                evohime_model_gateway::literouter_account::refresh_account_snapshot(
                                    &config,
                                )
                                .await
                            } else {
                                evohime_model_gateway::literouter_account::account_snapshot(&config)
                                    .await
                            };
                            (Some(route), credential_binding, result)
                        }
                        None => (None, None, Err("credential_unavailable".into())),
                    };
                    let payload = literouter_account_response(
                        &keys,
                        &request.model_id,
                        route.as_deref(),
                        credential_binding.as_deref(),
                        request.mode == "literouter_account_cached",
                        result,
                    );
                    self.write_response(
                        writer,
                        "literouter.account",
                        serde_json::to_vec(&payload)
                            .map_err(|error| FrameError::Io(error.to_string()))?,
                    )
                    .await?;
                    return Ok(());
                }
                if request.mode == "verify_free_access"
                    || request.mode == "verify_free_access_catalog_only"
                {
                    let payload = self
                        .run_manual_free_access_probe(
                            &request.model_id,
                            request.confirm_possible_cost,
                            request.mode == "verify_free_access_catalog_only",
                        )
                        .await;
                    self.write_response(
                        writer,
                        "free_access.probe",
                        serde_json::to_vec(&payload)
                            .map_err(|error| FrameError::Io(error.to_string()))?,
                    )
                    .await?;
                    return Ok(());
                }
                if request.mode == "hive_catalog" || request.mode == "hive_fallback_catalog" {
                    let is_fallback = request.mode == "hive_fallback_catalog";
                    let route_key = if is_fallback { "hive_fallback" } else { "hive" };
                    let event_type = if is_fallback {
                        "hive.fallback_model.catalog"
                    } else {
                        "hive.model.catalog"
                    };
                    let settings = self.journal.hive_settings().await.unwrap_or_default();
                    let (requested_profile, tier_mode) = if is_fallback {
                        parse_hive_catalog_profile_and_tier(
                            &request.model_id,
                            settings.hive_fallback_provider_profile.as_deref(),
                            settings.hive_fallback_model.as_deref(),
                        )
                    } else {
                        parse_hive_catalog_profile_and_tier(
                            &request.model_id,
                            settings.hive_provider_profile.as_deref(),
                            settings.hive_model.as_deref(),
                        )
                    };
                    let mut adjusted_config = self.gateway_config_snapshot();
                    if let Some(config) = adjusted_config.as_mut() {
                        let live_env = self.live_hive_env_snapshot();
                        let model = if is_fallback {
                            settings.hive_fallback_model.as_deref()
                        } else {
                            settings.hive_model.as_deref()
                        };
                        apply_hive_route(
                            config,
                            is_fallback,
                            requested_profile,
                            model,
                            live_env.as_ref(),
                        );
                        if is_fallback {
                            config.apply_hive_route_limits(
                                route_key,
                                settings.hive_fallback_provider_limits,
                                settings.hive_fallback_daily_token_quota,
                                settings.hive_fallback_quota_reset_utc_midnight,
                            );
                        } else {
                            config.apply_hive_route_limits(
                                route_key,
                                settings.hive_provider_limits,
                                settings.hive_daily_token_quota,
                                settings.hive_quota_reset_utc_midnight,
                            );
                        }
                    }
                    let route = adjusted_config
                        .as_ref()
                        .and_then(|config| config.routes.get(route_key));
                    let profile_label = route
                        .and_then(|r| r.provider_profile_id.map(|id| id.as_str()))
                        .or_else(|| route.map(|r| r.provider.as_str()))
                        .or(requested_profile)
                        .unwrap_or(if is_fallback { "" } else { "rout" });
                    let (models, error): (Vec<String>, Option<String>) = match route {
                        Some(route)
                            if route.provider
                                == evohime_model_gateway::providers::ProviderKind::Ollama =>
                        {
                            match evohime_model_gateway::fetch_model_catalog(route).await {
                                Ok(entries) => (entries.into_iter().map(|e| e.id).collect(), None),
                                Err(err) => {
                                    (Vec::new(), Some(safe_model_catalog_error_code(&err).into()))
                                }
                            }
                        }
                        Some(route) if route.configured() => {
                            match evohime_model_gateway::fetch_model_catalog(route).await {
                                Ok(entries) => (
                                    filter_catalog_entries_by_tier(
                                        route.provider,
                                        route.provider_profile_id,
                                        tier_mode,
                                        entries,
                                    )
                                    .into_iter()
                                    .map(|e| e.id)
                                    .collect(),
                                    None,
                                ),
                                Err(err) => {
                                    (Vec::new(), Some(safe_model_catalog_error_code(&err).into()))
                                }
                            }
                        }
                        _ => (Vec::new(), Some("provider_not_configured".into())),
                    };
                    let payload = serde_json::json!({
                        "profile": profile_label,
                        "tier": tier_mode,
                        "models": models,
                        "error": error,
                    });
                    let event = generated::EventEnvelope {
                        protocol: Some(protocol()),
                        sequence_id: 0,
                        task_id: String::new(),
                        event_type: event_type.into(),
                        payload: serde_json::to_vec(&payload).unwrap_or_default(),
                        core_instance_id: self.core_instance_id.clone(),
                        session_epoch: self.session_epoch,
                        event: None,
                    };
                    transport::write_frame(writer, &event.encode_to_vec()).await?;
                    return Ok(());
                }
                let payload = self
                    .fetch_model_catalog_payload(
                        &request.mode,
                        (!request.provider.is_empty()).then_some(request.provider.as_str()),
                        (!request.profile_id.is_empty()).then_some(request.profile_id.as_str()),
                    )
                    .await;
                let event = generated::EventEnvelope {
                    protocol: Some(protocol()),
                    sequence_id: 0,
                    task_id: String::new(),
                    event_type: "model.catalog".into(),
                    payload: serde_json::to_vec(&payload).unwrap_or_default(),
                    core_instance_id: self.core_instance_id.clone(),
                    session_epoch: self.session_epoch,
                    event: None,
                };
                transport::write_frame(writer, &event.encode_to_vec()).await?;
            }
            Some(generated::command_envelope::Command::UpdateProviderConfig(request)) => {
                let mut outcome = self.apply_live_provider_config(&request.env_json).await;
                // Correlate a bounded, opaque request ID; no credential data is
                // added to the response. Legacy clients ignore this field.
                if uuid::Uuid::parse_str(&request.request_id).is_ok() {
                    outcome["request_id"] = serde_json::json!(request.request_id);
                }
                let payload = serde_json::to_vec(&outcome)
                    .map_err(|error| FrameError::Io(error.to_string()))?;
                self.write_response(writer, "provider.config.updated", payload)
                    .await?;
            }

            _ => unreachable!("command routed to the wrong domain"),
        }
        Ok(())
    }

    pub(crate) async fn fetch_model_catalog_payload(
        &self,
        raw_mode: &str,
        requested_provider: Option<&str>,
        requested_profile_id: Option<&str>,
    ) -> serde_json::Value {
        let mode = if raw_mode == "paid" { "paid" } else { "free" };
        let route = self.gateway_config_snapshot().and_then(|config| {
            resolve_catalog_route(&config, requested_provider, requested_profile_id).cloned()
        });
        let provider = route
            .as_ref()
            .map(|route| route.provider.as_str().to_string())
            .unwrap_or_else(|| "unknown".into());
        let (mut entries, error, ollama, catalog_failure): (
            Vec<evohime_model_gateway::ModelCatalogEntry>,
            Option<String>,
            Option<serde_json::Value>,
            Option<crate::free_provider_reliability_routing::CatalogFailureCode>,
        ) = match route.as_ref() {
            Some(route)
                if route.provider == evohime_model_gateway::providers::ProviderKind::Ollama =>
            {
                let hardware = crate::local_model_runtime_manager::discover_hardware()
                    .map_err(|error| error.to_string());
                match hardware {
                    Ok(hardware) => {
                        let device =
                            evohime_model_gateway::providers::ollama::OllamaDeviceProfile {
                                cpu_threads: hardware.cpu_threads,
                                ram_bytes: hardware.ram_bytes,
                                disk_free_bytes: hardware.disk_free_bytes,
                                accelerator_bytes: hardware.accelerator_bytes,
                            };
                        match evohime_model_gateway::providers::ollama::fetch_catalog(
                            &route.literouter,
                            device.clone(),
                        )
                        .await
                        {
                            Ok(catalog) => {
                                // Collect entries and enforce IPC frame size limits
                                let mut entries = catalog.installed.clone();
                                // Serialize to check size against MAX_FRAME_BYTES
                                if let Ok(serialized) = serde_json::to_vec(&entries) {
                                    tracing::info!("Model catalog serialized size: {} bytes, entries count: {}", serialized.len(), entries.len());
                                    if serialized.len() > evohime_desktop_ipc::MAX_FRAME_BYTES {
                                        // Simple hard cap to avoid oversized frames
                                        const HARD_CAP: usize = 200;
                                        entries.truncate(HARD_CAP);
                                        // If still too big, iteratively shrink
                                        while let Ok(s) = serde_json::to_vec(&entries) {
                                            if s.len() <= evohime_desktop_ipc::MAX_FRAME_BYTES {
                                                break;
                                            }
                                            if entries.is_empty() {
                                                break;
                                            }
                                            entries.truncate(entries.len().saturating_sub(10));
                                        }
                                    }
                                }
                                let projection = serde_json::json!({
                                    "device": catalog.device,
                                    "recommendations": catalog.recommendations,
                                    "installed": entries.iter().map(|entry| entry.id.clone()).collect::<Vec<_>>(),
                                    "error": null,
                                });
                                (entries, None, Some(projection), None)
                            }
                            Err(error) => {
                                let recommendations =
                                    evohime_model_gateway::providers::ollama::recommend_models(
                                        &device,
                                        &[],
                                    );
                                let error_code = safe_model_catalog_error_code(&error);
                                (
                                            Vec::new(),
                                            Some(error_code.into()),
                                            Some(serde_json::json!({
                                                "device": device,
                                                "recommendations": recommendations,
                                                "installed": [],
                                                "error": error_code,
                                            })),
                                            Some(crate::free_provider_reliability_routing::classify_catalog_error(&error)),
                                        )
                            }
                        }
                    }
                    Err(_) => (
                        Vec::new(),
                        Some("hardware_discovery_failed".into()),
                        Some(serde_json::json!({
                            "recommendations": [],
                            "installed": [],
                            "error": "hardware_discovery_failed",
                        })),
                        Some(crate::free_provider_reliability_routing::CatalogFailureCode::Unknown),
                    ),
                }
            }
            Some(route) => match evohime_model_gateway::fetch_model_catalog(route).await {
                Ok(entries) => (
                    filter_catalog_entries_by_tier(
                        route.provider,
                        route.provider_profile_id,
                        mode,
                        entries,
                    ),
                    None,
                    None,
                    None,
                ),
                Err(error) => (
                    Vec::new(),
                    Some(safe_model_catalog_error_code(&error).into()),
                    None,
                    Some(crate::free_provider_reliability_routing::classify_catalog_error(&error)),
                ),
            },
            None => (
                Vec::new(),
                Some("provider_not_configured".into()),
                None,
                None,
            ),
        };
        if let Some(ref route) = route {
            let cached_entries = self
                .remember_provider_catalog_snapshot(route, &entries, catalog_failure)
                .await;
            if entries.is_empty() {
                if let Some(cached_entries) = cached_entries {
                    entries = filter_catalog_entries_by_tier(
                        route.provider,
                        route.provider_profile_id,
                        mode,
                        cached_entries,
                    );
                }
            }
        }
        let selected_model = self.selected_model.get();
        let provider_catalog = if let Some(ref route) = route {
            self.provider_catalog_projection(route, selected_model.as_deref())
                .await
        } else {
            serde_json::json!({
                "schema_version": 1,
                "provider": null,
                "catalog": { "state": "unobserved", "model_count": 0 },
                "models": [],
                "redacted": true,
            })
        };
        // Лимиты переживают сессию: планировщик контекста и ревью
        // должны знать окно модели ещё до первого обновления каталога,
        // а неудачный запрос не должен стирать то, что уже известно.
        self.remember_model_limits(&provider, &entries).await;
        let models = entries
            .iter()
            .map(|entry| entry.id.clone())
            .collect::<Vec<_>>();
        let limits = entries
            .iter()
            .map(|entry| {
                (
                    entry.id.clone(),
                    serde_json::json!({
                        "context": entry.context_tokens,
                        "maxOutput": entry.max_output_tokens,
                    }),
                )
            })
            .collect::<serde_json::Map<_, _>>();
        serde_json::json!({
            "mode": mode,
            "models": models,
            "limits": limits,
            "error": if provider == "ollama" { None } else { error },
            "ollama": ollama,
            "provider_catalog": provider_catalog,
        })
    }

    fn live_hive_env_snapshot(&self) -> Option<HashMap<String, String>> {
        self.live_hive_env.read().ok().and_then(|v| v.clone())
    }

    async fn apply_live_provider_config(&self, env_json: &[u8]) -> serde_json::Value {
        const MAX_ENV_JSON_BYTES: usize = 512 * 1024;
        if env_json.len() > MAX_ENV_JSON_BYTES {
            return serde_json::json!({ "applied": false, "error": "payload_too_large" });
        }
        let Ok(vars) = serde_json::from_slice::<HashMap<String, String>>(env_json) else {
            return serde_json::json!({ "applied": false, "error": "invalid_payload" });
        };
        // The authenticated shell can update its CLI default without rebuilding
        // or touching API/Hive configuration. Full API snapshots never change it.
        if vars.len() == 1 {
            if let Some(model) = vars.get("CODEX_MODEL") {
                if model.is_empty()
                    || model.len() > 128
                    || model.chars().any(|c| c.is_whitespace() || c.is_control())
                {
                    return serde_json::json!({ "applied": false, "error": "invalid_codex_model" });
                }
                self.selected_codex_model.set(model);
                return serde_json::json!({ "applied": true });
            }
        }
        let mut config = match evohime_model_gateway::ModelGatewayConfig::from_env_map(&vars) {
            Ok(config) => config,
            Err(error) => {
                return serde_json::json!({
                    "applied": false,
                    "error": error.to_string(),
                });
            }
        };
        let mut hive_env: HashMap<String, String> = vars
            .iter()
            .filter(|(name, _)| {
                matches!(
                    name.as_str(),
                    "HIVE_API_KEYS_JSON" | "HIVE_FALLBACK_API_KEYS_JSON"
                )
            })
            .map(|(name, value)| (name.clone(), value.clone()))
            .collect();
        // Missing maps mean no keys in the modern store, not stale startup credentials.
        // Preserve the legacy single-key input when explicitly provided.
        for (map, legacy) in [
            ("HIVE_API_KEYS_JSON", "HIVE_API_KEY"),
            ("HIVE_FALLBACK_API_KEYS_JSON", "HIVE_FALLBACK_API_KEY"),
        ] {
            if !vars.contains_key(legacy) {
                hive_env.entry(map.into()).or_insert_with(|| "{}".into());
            }
        }
        if let Ok(hive_settings) = self.journal.hive_settings().await {
            apply_hive_settings_to_gateway_config(&mut config, &hive_settings, Some(&hive_env));
        }
        let gateway = match evohime_model_gateway::ModelGateway::from_config(&config) {
            Ok(gateway) => gateway,
            Err(error) => {
                return serde_json::json!({
                    "applied": false,
                    "error": error.to_string(),
                });
            }
        };
        let probe_policy = vars
            .get("MODEL_PROVIDER_FREE_ACCESS_PROBE_POLICY")
            .map(|value| crate::free_access_probe::FreeAccessProbePolicy::parse(value))
            .unwrap_or_default();
        let probe_consent = vars
            .get("MODEL_PROVIDER_FREE_ACCESS_PROBE_CONSENT_BINDING")
            .cloned();
        let routing_mode = vars
            .get("MODEL_FREE_ACCESS_ROUTING_MODE")
            .map(|value| crate::free_access_probe::FreeAccessRoutingMode::parse(value))
            .unwrap_or_default();
        let allow_paid = vars
            .get("MODEL_FREE_ACCESS_ALLOW_PAID_FALLBACK")
            .is_some_and(|value| value.eq_ignore_ascii_case("true"));
        let probe_coordinator = crate::free_access_probe::FreeAccessProbeCoordinator::new(
            config.clone(),
            self.journal.clone(),
            self.free_access_evidence.clone(),
            self.free_access_probe_guard.clone(),
            probe_policy,
            probe_consent,
            self.free_access_probe_cancellation.clone(),
        );
        let preflight = std::sync::Arc::new(
            crate::free_provider_reliability_routing::ProviderCatalogRoutePreflight::new(
                config.clone(),
                self.provider_catalog_snapshots.clone(),
            )
            .with_quota_journal(self.journal.clone())
            .with_free_access_policy(
                routing_mode,
                allow_paid,
                Some(probe_coordinator),
                self.free_access_evidence.clone(),
            ),
        );
        let gateway = std::sync::Arc::new(gateway.with_route_preflight(preflight));
        let snapshot = config
            .routes
            .get(&config.default_route)
            .map(|route| ModelConfigSnapshot {
                provider: route.provider.as_str().to_string(),
                route: config.default_route.clone(),
                model: route.literouter.model.clone(),
                configured: route.configured(),
            });
        if let Ok(mut guard) = self.live_hive_env.write() {
            *guard = Some(hive_env);
        }
        if let Ok(mut guard) = self.gateway_config.write() {
            *guard = Some(config);
        }
        if let Ok(mut guard) = self.model_config.write() {
            *guard = snapshot.clone();
        }
        if let Some(slot) = self.shared_gateway.as_ref() {
            if let Ok(mut guard) = slot.write() {
                *guard = gateway;
            }
        }
        self.notify_observation_settings_changed();
        tracing::info!("live provider configuration applied for upcoming tasks");
        serde_json::json!({
            "applied": true,
            "modelConfig": snapshot,
        })
    }

    /// Reapplies durable Hive route, model, limit, and weight overrides onto
    /// the live gateway configuration for upcoming Hive steps.
    pub(crate) async fn refresh_hive_gateway_routes(
        &self,
        hive_settings: &crate::hive_settings::HiveSettings,
    ) {
        let Some(mut config) = self.gateway_config_snapshot() else {
            return;
        };
        let live_env = self.live_hive_env_snapshot();
        apply_hive_settings_to_gateway_config(&mut config, hive_settings, live_env.as_ref());
        let gateway = match evohime_model_gateway::ModelGateway::from_config(&config) {
            Ok(gateway) => gateway,
            Err(error) => {
                tracing::warn!(
                    %error,
                    "failed to rebuild model gateway after Hive settings update"
                );
                return;
            }
        };
        let probe_policy = std::env::var("MODEL_PROVIDER_FREE_ACCESS_PROBE_POLICY")
            .map(|value| crate::free_access_probe::FreeAccessProbePolicy::parse(&value))
            .unwrap_or_default();
        let probe_consent = std::env::var("MODEL_PROVIDER_FREE_ACCESS_PROBE_CONSENT_BINDING").ok();
        let routing_mode = std::env::var("MODEL_FREE_ACCESS_ROUTING_MODE")
            .map(|value| crate::free_access_probe::FreeAccessRoutingMode::parse(&value))
            .unwrap_or_default();
        let allow_paid = std::env::var("MODEL_FREE_ACCESS_ALLOW_PAID_FALLBACK")
            .is_ok_and(|value| value.eq_ignore_ascii_case("true"));
        let probe_coordinator = crate::free_access_probe::FreeAccessProbeCoordinator::new(
            config.clone(),
            self.journal.clone(),
            self.free_access_evidence.clone(),
            self.free_access_probe_guard.clone(),
            probe_policy,
            probe_consent,
            self.free_access_probe_cancellation.clone(),
        );
        let preflight = std::sync::Arc::new(
            crate::free_provider_reliability_routing::ProviderCatalogRoutePreflight::new(
                config.clone(),
                self.provider_catalog_snapshots.clone(),
            )
            .with_quota_journal(self.journal.clone())
            .with_free_access_policy(
                routing_mode,
                allow_paid,
                Some(probe_coordinator),
                self.free_access_evidence.clone(),
            ),
        );
        let gateway = std::sync::Arc::new(gateway.with_route_preflight(preflight));
        if let Ok(mut guard) = self.gateway_config.write() {
            *guard = Some(config);
        }
        if let Some(slot) = self.shared_gateway.as_ref() {
            if let Ok(mut guard) = slot.write() {
                *guard = gateway;
            }
        }
        tracing::info!(
            hive_provider_profile = ?hive_settings.hive_provider_profile,
            hive_model = ?hive_settings.hive_model,
            hive_fallback_provider_profile = ?hive_settings.hive_fallback_provider_profile,
            hive_fallback_model = ?hive_settings.hive_fallback_model,
            "live Hive gateway routes refreshed for upcoming steps"
        );
    }
}

fn apply_hive_route(
    config: &mut evohime_model_gateway::ModelGatewayConfig,
    fallback: bool,
    profile: Option<&str>,
    model: Option<&str>,
    live_env: Option<&HashMap<String, String>>,
) {
    if let Some(vars) = live_env {
        config.apply_hive_route_from_env_map(fallback, profile, model, vars);
    } else if fallback {
        config.apply_hive_fallback_route_overrides(profile, model);
    } else {
        config.apply_hive_route_overrides(profile, model);
    }
}

fn apply_hive_settings_to_gateway_config(
    config: &mut evohime_model_gateway::ModelGatewayConfig,
    hive_settings: &crate::hive_settings::HiveSettings,
    live_env: Option<&HashMap<String, String>>,
) {
    apply_hive_route(
        config,
        false,
        hive_settings.hive_provider_profile.as_deref(),
        hive_settings.hive_model.as_deref(),
        live_env,
    );
    apply_hive_route(
        config,
        true,
        hive_settings.hive_fallback_provider_profile.as_deref(),
        hive_settings.hive_fallback_model.as_deref(),
        live_env,
    );
    config.apply_hive_route_limits_with_schedule(
        "hive",
        hive_settings.hive_provider_limits,
        hive_settings.hive_daily_token_quota,
        hive_settings.primary_reset_schedule(),
    );
    config.apply_hive_route_limits_with_schedule(
        "hive_fallback",
        hive_settings.hive_fallback_provider_limits,
        hive_settings.hive_fallback_daily_token_quota,
        hive_settings.fallback_reset_schedule(),
    );
    config.apply_hive_request_interval(hive_settings.hive_request_interval_ms);
    config.apply_hive_route_model_weights(
        "hive",
        hive_settings
            .active_model_token_weights(false)
            .into_iter()
            .map(|(m, w)| (m, w.token_multiplier, w.cache_token_multiplier)),
    );
    config.apply_hive_route_model_weights(
        "hive_fallback",
        hive_settings
            .active_model_token_weights(true)
            .into_iter()
            .map(|(m, w)| (m, w.token_multiplier, w.cache_token_multiplier)),
    );
}

fn resolve_catalog_route<'a>(
    config: &'a evohime_model_gateway::ModelGatewayConfig,
    provider: Option<&str>,
    profile_id: Option<&str>,
) -> Option<&'a evohime_model_gateway::ModelRouteConfig> {
    let requested_provider = provider.map(str::trim).filter(|value| !value.is_empty());
    let requested_profile = profile_id.map(str::trim).filter(|value| !value.is_empty());
    let inspection_only = |route_id: &str, route: &evohime_model_gateway::ModelRouteConfig| {
        route_id.starts_with("literouter-key-")
            && route.provider == evohime_model_gateway::providers::ProviderKind::LiteRouter
    };
    if requested_provider.is_none() && requested_profile.is_none() {
        return config
            .routes
            .get(&config.default_route)
            .filter(|route| !inspection_only(&config.default_route, route));
    }

    let requested_kind =
        requested_provider.and_then(evohime_model_gateway::providers::ProviderKind::parse);
    let matches_provider =
        |route_id: &str, route: &evohime_model_gateway::ModelRouteConfig| -> bool {
            if inspection_only(route_id, route) {
                return false;
            }
            let Some(req_provider) = requested_provider else {
                return true;
            };
            route_id.eq_ignore_ascii_case(req_provider)
                || route.provider.as_str().eq_ignore_ascii_case(req_provider)
                || requested_kind.is_some_and(|kind| route.provider == kind)
        };

    if let Some(req_profile) = requested_profile {
        let mut matching: Vec<(&String, &evohime_model_gateway::ModelRouteConfig)> = config
            .routes
            .iter()
            .filter(|(route_id, route)| {
                let profile_matches = route
                    .provider_profile_id
                    .is_some_and(|id| id.as_str().eq_ignore_ascii_case(req_profile))
                    || route_id.eq_ignore_ascii_case(req_profile);
                profile_matches && matches_provider(route_id, route)
            })
            .collect();
        matching.sort_by_key(|(route_id, _)| *route_id);
        if let Some((_, route)) = matching
            .iter()
            .find(|(route_id, _)| *route_id == &config.default_route)
        {
            return Some(route);
        }
        return matching.first().map(|(_, route)| *route);
    }

    if let Some(default_route) = config.routes.get(&config.default_route) {
        if matches_provider(&config.default_route, default_route) {
            return Some(default_route);
        }
    }
    let mut matching: Vec<(&String, &evohime_model_gateway::ModelRouteConfig)> = config
        .routes
        .iter()
        .filter(|(route_id, route)| matches_provider(route_id, route))
        .collect();
    matching.sort_by_key(|(route_id, _)| *route_id);
    matching.first().map(|(_, route)| *route)
}

#[cfg(test)]
mod tests {
    use super::*;
    use evohime_desktop_ipc::MAX_FRAME_BYTES;

    #[test]
    fn catalog_never_implicitly_selects_an_inspection_only_credential() {
        use evohime_model_gateway::{ModelGatewayConfig, ModelRouteConfig};
        let config = ModelGatewayConfig {
            default_route: "default".into(),
            routes: HashMap::from([
                (
                    "default".into(),
                    ModelRouteConfig::openai_compatible(
                        "fixture-main",
                        "https://api.example.test/v1",
                        "fixture/model",
                    ),
                ),
                (
                    "literouter-key-other".into(),
                    ModelRouteConfig::literouter(
                        "fixture-other",
                        "https://api.literouter.com/v1",
                        "fixture/model",
                    ),
                ),
            ]),
        };
        assert!(resolve_catalog_route(&config, None, None).is_some());
        assert!(resolve_catalog_route(&config, Some("literouter"), None).is_none());
        assert!(resolve_catalog_route(&config, Some("literouter-key-other"), None).is_none());
        assert!(config.routes.contains_key("literouter-key-other"));
    }

    #[test]
    fn account_response_identifies_requested_and_resolved_route_without_credentials() {
        let payload = literouter_account_response(
            &["literouter".into(), "literouter-key-other".into()],
            "literouter-key-other",
            Some("literouter-key-other"),
            Some("credential:11111111-1111-4111-8111-111111111111"),
            true,
            Err("network_error".into()),
        );
        assert_eq!(payload["requested_route"], "literouter-key-other");
        assert_eq!(payload["route"], "literouter-key-other");
        assert_eq!(
            payload["credential_binding"],
            "credential:11111111-1111-4111-8111-111111111111"
        );
        assert_eq!(payload["cached_only"], true);
        assert_eq!(payload["error"], "network_error");
        assert_eq!(payload["keys"].as_array().unwrap().len(), 2);
    }

    #[test]
    fn model_catalog_error_projection_is_bounded_and_does_not_include_details() {
        let cases = [
            (
                evohime_model_gateway::providers::ProviderError::Config(
                    "provider API key is not configured".into(),
                ),
                "provider_configuration_error",
            ),
            (
                evohime_model_gateway::providers::ProviderError::Http(
                    "error sending request to https://provider.test/models: operation timed out"
                        .into(),
                ),
                "provider_timeout",
            ),
            (
                evohime_model_gateway::providers::ProviderError::Api(
                    "provider model catalog response is invalid: secret-token".into(),
                ),
                "catalog_response_invalid",
            ),
            (
                evohime_model_gateway::providers::ProviderError::Api(
                    "provider model catalog request failed with HTTP 401".into(),
                ),
                "provider_configuration_error",
            ),
            (
                evohime_model_gateway::providers::ProviderError::Api(
                    "provider model catalog request failed with HTTP 503".into(),
                ),
                "provider_transport_error",
            ),
            (
                evohime_model_gateway::providers::ProviderError::Stream(
                    "stream ended at https://provider.test".into(),
                ),
                "catalog_stream_error",
            ),
        ];

        for (error, expected) in cases {
            let code = safe_model_catalog_error_code(&error);
            assert_eq!(code, expected);
            assert!(!code.contains("provider.test"));
            assert!(!code.contains("secret"));
        }
    }

    #[test]
    fn model_catalog_limits_have_stable_safe_codes() {
        assert_eq!(
            safe_model_catalog_error_code(&evohime_model_gateway::providers::ProviderError::Api(
                "provider model catalog contains too many entries".into(),
            )),
            "catalog_too_many_entries"
        );
        assert_eq!(
            safe_model_catalog_error_code(&evohime_model_gateway::providers::ProviderError::Api(
                "provider model catalog request failed with HTTP 401".into(),
            )),
            "provider_configuration_error"
        );
        assert_eq!(
            safe_model_catalog_error_code(&evohime_model_gateway::providers::ProviderError::Api(
                "provider model catalog request failed with HTTP 503".into(),
            )),
            "provider_transport_error"
        );
        assert_eq!(
            safe_model_catalog_error_code(&evohime_model_gateway::providers::ProviderError::Api(
                "provider model catalog response exceeds size limit".into(),
            )),
            "catalog_response_too_large"
        );
        assert_eq!(
            safe_model_catalog_error_code(&evohime_model_gateway::providers::ProviderError::Api(
                "provider model catalog request failed with HTTP 404".into(),
            )),
            "catalog_model_not_found"
        );
    }

    #[test]
    fn filter_catalog_entries_by_tier_applies_only_to_suffix_based_providers() {
        let entry = |id: &str| evohime_model_gateway::ModelCatalogEntry {
            id: id.into(),
            context_tokens: None,
            max_output_tokens: None,
        };
        let literouter_entries = vec![entry("deepseek:free"), entry("gpt-4o")];
        let free_only = filter_catalog_entries_by_tier(
            evohime_model_gateway::providers::ProviderKind::LiteRouter,
            None,
            "free",
            literouter_entries.clone(),
        );
        assert_eq!(
            free_only.iter().map(|e| e.id.as_str()).collect::<Vec<_>>(),
            vec!["deepseek:free"]
        );
        let paid_only = filter_catalog_entries_by_tier(
            evohime_model_gateway::providers::ProviderKind::LiteRouter,
            None,
            "paid",
            literouter_entries,
        );
        assert_eq!(
            paid_only.iter().map(|e| e.id.as_str()).collect::<Vec<_>>(),
            vec!["gpt-4o"]
        );

        for (mode, expected) in [("free", "model:free"), ("paid", "model")] {
            let entries = filter_catalog_entries_by_tier(
                evohime_model_gateway::providers::ProviderKind::OpenAICompatible,
                Some(evohime_model_gateway::ProviderProfileId::UnoRouter),
                mode,
                vec![entry("model:free"), entry("model")],
            );
            assert_eq!(entries.len(), 1);
            assert_eq!(entries[0].id, expected);
        }

        let deepseek_entries = vec![entry("deepseek-flash(1)"), entry("deepseek-v4-pro")];
        let filtered_deepseek = filter_catalog_entries_by_tier(
            evohime_model_gateway::providers::ProviderKind::OpenAICompatible,
            None,
            "free",
            deepseek_entries,
        );
        assert_eq!(
            filtered_deepseek
                .iter()
                .map(|e| e.id.as_str())
                .collect::<Vec<_>>(),
            vec!["deepseek-flash(1)", "deepseek-v4-pro"]
        );

        let responses_entries = vec![entry("gpt-4.1"), entry("o3-mini")];
        let filtered_responses = filter_catalog_entries_by_tier(
            evohime_model_gateway::providers::ProviderKind::OpenAIResponses,
            None,
            "free",
            responses_entries,
        );
        assert_eq!(
            filtered_responses
                .iter()
                .map(|e| e.id.as_str())
                .collect::<Vec<_>>(),
            vec!["gpt-4.1", "o3-mini"]
        );
    }

    #[test]
    fn parse_hive_catalog_profile_and_tier_resolves_explicit_and_inferred_tiers() {
        assert_eq!(
            parse_hive_catalog_profile_and_tier("literouter:free", Some("rout"), Some("gpt-4o")),
            (Some("literouter"), "free")
        );
        assert_eq!(
            parse_hive_catalog_profile_and_tier(
                "literouter:paid",
                Some("rout"),
                Some("deepseek:free")
            ),
            (Some("literouter"), "paid")
        );
        assert_eq!(
            parse_hive_catalog_profile_and_tier(
                "literouter",
                None,
                Some("glm-5.3-flash-cheap:free")
            ),
            (Some("literouter"), "free")
        );
        assert_eq!(
            parse_hive_catalog_profile_and_tier("literouter", None, Some("claude-3-7-sonnet")),
            (Some("literouter"), "paid")
        );
        assert_eq!(
            parse_hive_catalog_profile_and_tier("", Some("literouter"), None),
            (Some("literouter"), "free")
        );
    }

    #[tokio::test]
    async fn apply_live_provider_config_updates_shared_gateway_for_new_tasks_without_mutating_existing_snapshot(
    ) {
        let dir = tempfile::tempdir().expect("tempdir");
        let journal = EventJournal::open(dir.path().join("events.db")).expect("open journal");
        let initial_gateway = Arc::new(evohime_model_gateway::mock_gateway(vec!["old".into()]));
        let shared_slot: crate::core_agent::SharedModelGateway =
            Arc::new(std::sync::RwLock::new(Arc::clone(&initial_gateway)));
        let bridge = IpcBridge::new(journal).with_shared_gateway(Arc::clone(&shared_slot));

        let existing_task_gateway = shared_slot.read().expect("read lock").clone();
        assert_eq!(existing_task_gateway.model_name(), "mock-model");
        let dedicated = serde_json::to_vec(&serde_json::json!({"CODEX_MODEL": "gpt-5.6-sol"}))
            .expect("serialize Codex selection");
        assert_eq!(
            bridge.apply_live_provider_config(&dedicated).await["applied"],
            serde_json::json!(true)
        );
        assert_eq!(
            shared_slot.read().expect("read lock").model_name(),
            "mock-model"
        );

        let env_map = serde_json::json!({
            "MODEL_PROVIDER": "openai_compatible",
            "OPENAI_API_KEY": "sk-new-live-key",
            "OPENAI_BASE_URL": "https://api.example.com/v1",
            "OPENAI_MODEL": "gpt-4o-mini",
            "CODEX_MODEL": "stale-codex-model",
            "MODEL_PROVIDER_MODEL_RATE_LIMITS_JSON": r#"{"*":{"enabled":true,"rpm":15,"daily_token_quota":10000,"reset_schedule_enabled":true,"reset_time_minutes":120,"reset_utc_offset_hours":2}}"#
        });
        let payload = serde_json::to_vec(&env_map).expect("serialize env map");
        let outcome = bridge.apply_live_provider_config(&payload).await;
        assert_eq!(outcome["applied"], serde_json::json!(true));
        assert_eq!(
            bridge.selected_codex_model.get().as_deref(),
            Some("gpt-5.6-sol")
        );

        let next_task_gateway = shared_slot.read().expect("read lock").clone();
        assert_eq!(next_task_gateway.model_name(), "gpt-4o-mini");
        assert_eq!(
            next_task_gateway
                .default_route_rate_limits()
                .and_then(|limits| limits.get("*"))
                .map(|limit| limit.rpm),
            Some(15)
        );
        // Existing task still holds its original gateway snapshot.
        assert_eq!(existing_task_gateway.model_name(), "mock-model");
        assert_eq!(
            bridge.current_model_config().map(|cfg| cfg.model),
            Some("gpt-4o-mini".to_string())
        );

        let invalid = serde_json::json!({
            "MODEL_PROVIDER": "mock",
            "CODEX_MODEL": "gpt-5.6-luna"
        });
        let invalid_payload = serde_json::to_vec(&invalid).expect("serialize invalid config");
        assert_eq!(
            bridge.apply_live_provider_config(&invalid_payload).await["applied"],
            serde_json::json!(false)
        );
        assert_eq!(
            bridge.selected_codex_model.get().as_deref(),
            Some("gpt-5.6-sol")
        );

        let mut api_only = env_map;
        if let Some(object) = api_only.as_object_mut() {
            object.remove("CODEX_MODEL");
        }
        let api_only_payload = serde_json::to_vec(&api_only).expect("serialize API-only config");
        assert_eq!(
            bridge.apply_live_provider_config(&api_only_payload).await["applied"],
            serde_json::json!(true)
        );
        assert_eq!(
            bridge.selected_codex_model.get().as_deref(),
            Some("gpt-5.6-sol")
        );
    }

    #[tokio::test]
    async fn live_hive_credentials_support_switching_and_clearing_profiles() {
        let dir = tempfile::tempdir().expect("tempdir");
        let journal = EventJournal::open(dir.path().join("events.db")).expect("open journal");
        let bridge = IpcBridge::new(journal);
        let mut vars = serde_json::json!({
            "MODEL_PROVIDER": "openai_compatible",
            "OPENAI_API_KEY": "sk-chat-key",
            "OPENAI_BASE_URL": "https://api.example.com/v1",
            "HIVE_API_KEYS_JSON": r#"{"unorouter":"sk-primary"}"#,
            "HIVE_FALLBACK_API_KEYS_JSON": r#"{"unorouter":"sk-fallback"}"#
        });
        let payload = serde_json::to_vec(&vars).expect("serialize env map");
        assert_eq!(
            bridge.apply_live_provider_config(&payload).await["applied"],
            true
        );
        for key in ["hive_provider_profile", "hive_fallback_provider_profile"] {
            let raw = bridge
                .set_hive_setting(key, "unorouter", "shell")
                .await
                .expect("save profile");
            let result: serde_json::Value = serde_json::from_slice(&raw).expect("response");
            assert_eq!(result["accepted"], true);
        }
        let config = bridge.gateway_config_snapshot().expect("gateway config");
        assert_eq!(config.routes["hive"].literouter.api_key, "sk-primary");
        assert_eq!(
            config.routes["hive_fallback"].literouter.api_key,
            "sk-fallback"
        );
        vars["HIVE_API_KEYS_JSON"] = serde_json::json!("{}");
        let payload = serde_json::to_vec(&vars).expect("serialize cleared keys");
        assert_eq!(
            bridge.apply_live_provider_config(&payload).await["applied"],
            true
        );
        let config = bridge.gateway_config_snapshot().expect("gateway config");
        assert!(!config.routes.contains_key("hive"));
        assert_eq!(
            config.routes["hive_fallback"].literouter.api_key,
            "sk-fallback"
        );
    }

    #[tokio::test]
    async fn set_hive_model_rebuilds_shared_gateway_hive_route_for_new_tasks() {
        let dir = tempfile::tempdir().expect("tempdir");
        let journal = EventJournal::open(dir.path().join("events.db")).expect("open journal");
        let initial_gateway = Arc::new(evohime_model_gateway::mock_gateway(vec!["old".into()]));
        let shared_slot: crate::core_agent::SharedModelGateway =
            Arc::new(std::sync::RwLock::new(Arc::clone(&initial_gateway)));
        let bridge = IpcBridge::new(journal).with_shared_gateway(Arc::clone(&shared_slot));

        let env_map = serde_json::json!({
            "MODEL_PROVIDER": "openai_compatible",
            "OPENAI_API_KEY": "sk-chat-key",
            "OPENAI_BASE_URL": "https://api.example.com/v1",
            "OPENAI_MODEL": "gpt-4o-mini",
            "HIVE_API_KEY": "sk-hive-key",
            "HIVE_MODEL": "openai/gpt-6-luna"
        });
        let payload = serde_json::to_vec(&env_map).expect("serialize env map");
        let outcome = bridge.apply_live_provider_config(&payload).await;
        assert_eq!(outcome["applied"], serde_json::json!(true));

        let existing_task_gateway = shared_slot.read().expect("read lock").clone();
        assert_eq!(
            existing_task_gateway
                .route_model_name("hive")
                .expect("initial hive route"),
            "openai/gpt-6-luna"
        );

        let raw = bridge
            .set_hive_setting("hive_model", "openai/gpt-6-luna@main", "shell")
            .await
            .expect("set hive_model");
        let parsed: serde_json::Value = serde_json::from_slice(&raw).expect("parse response");
        assert_eq!(parsed["accepted"], serde_json::json!(true));
        assert_eq!(
            parsed["hive_model"],
            serde_json::json!("openai/gpt-6-luna@main")
        );

        let next_task_gateway = shared_slot.read().expect("read lock").clone();
        assert_eq!(
            next_task_gateway
                .route_model_name("hive")
                .expect("updated hive route"),
            "openai/gpt-6-luna@main"
        );
        assert_eq!(
            bridge
                .gateway_config_snapshot()
                .and_then(|cfg| cfg.routes.get("hive").map(|r| r.literouter.model.clone())),
            Some("openai/gpt-6-luna@main".to_string())
        );
        // Existing in-flight task still keeps its original snapshot.
        assert_eq!(
            existing_task_gateway
                .route_model_name("hive")
                .expect("existing hive route"),
            "openai/gpt-6-luna"
        );
    }

    #[tokio::test]
    async fn live_hive_route_metadata_is_redacted_and_excludes_global_providers() {
        let dir = tempfile::tempdir().expect("tempdir");
        let journal = EventJournal::open(dir.path().join("events.db")).expect("journal");
        let bridge = IpcBridge::new(journal);
        bridge
            .set_hive_setting("hive_provider_profile", "deepseek", "shell")
            .await
            .expect("save Hive provider");
        bridge
            .set_hive_setting("hive_model", "deepseek-flash", "shell")
            .await
            .expect("save Hive model");
        let vars = serde_json::json!({
            "MODEL_PROVIDER": "openai_compatible",
            "OPENAI_API_KEY": "sk-chat-credential",
            "OPENAI_BASE_URL": "https://private-chat.example/v1",
            "OPENAI_MODEL": "chat-only",
            "HIVE_API_KEYS_JSON": "{\"deepseek\":\"sk-private-hive-credential\"}"
        });
        let payload = serde_json::to_vec(&vars).expect("env");
        assert_eq!(
            bridge.apply_live_provider_config(&payload).await["applied"],
            true
        );
        let response = bridge
            .get_hive_model_usage(&generated::GetHiveModelUsageCommand {
                schema_version: 1,
                request_id: "hive-route-test".into(),
                operation: "hive_routes".into(),
                provider: String::new(),
                model: String::new(),
                route_scope: String::new(),
                start_ms: 0,
                now_ms: 0,
                minute_window_ms: 0,
                hour_window_ms: 0,
                day_window_ms: 0,
            })
            .await
            .expect("route metadata");
        let decoded: serde_json::Value = serde_json::from_slice(&response).expect("decode");
        assert_eq!(decoded["ok"], true);
        assert_eq!(
            decoded["routes"]["hive"]["literouter"]["model"],
            "deepseek-flash"
        );
        assert_eq!(
            decoded["routes"]["hive"]["literouter"]["api_key"],
            "configured"
        );
        assert!(decoded["routes"]["default"].is_null());
        let serialized = String::from_utf8(response).expect("utf8");
        assert!(!serialized.contains("sk-private-hive-credential"));
        assert!(!serialized.contains("sk-chat-credential"));
        assert!(!serialized.contains("private-chat.example"));
    }
}
