#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

#[cfg(not(target_os = "linux"))]
use std::io::Write;
#[cfg(any(windows, target_os = "linux"))]
use std::process::ExitCode;

#[cfg(not(target_os = "linux"))]
macro_rules! console_line {
    ($($arg:tt)*) => {{
        let _ = writeln!(std::io::stdout(), $($arg)*);
    }};
}

#[cfg(any(windows, target_os = "linux"))]
fn main() -> ExitCode {
    tracing_subscriber::fmt()
        .with_env_filter(
            match tracing_subscriber::EnvFilter::try_from_default_env() {
                Ok(filter) => filter,
                Err(error) => {
                    tracing::debug!(%error, "invalid RUST_LOG filter; using default");
                    tracing_subscriber::EnvFilter::new("evohime_core=info")
                }
            },
        )
        .with_target(false)
        .init();
    let runtime_thread = match std::thread::Builder::new()
        // Debug startup has a large async state machine. The default process
        // stack is too small on Windows and can overflow before Core finishes
        // establishing its IPC listener.
        .stack_size(8 * 1024 * 1024)
        .spawn(|| {
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .map_err(|error| -> Box<dyn std::error::Error + Send + Sync> { Box::new(error) })?;
            runtime.block_on(run())
        }) {
        Ok(thread) => thread,
        Err(error) => {
            eprintln!("failed to create Core runtime thread: {error}");
            return ExitCode::FAILURE;
        }
    };
    match runtime_thread.join() {
        Ok(result) => result.map_or_else(handle_fatal_error, |_| ExitCode::SUCCESS),
        Err(_) => {
            eprintln!("evohime-core runtime thread panicked");
            ExitCode::FAILURE
        }
    }
}

#[cfg(any(windows, target_os = "linux"))]
async fn run() -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let startup_started = std::time::Instant::now();
    // Console commands never create a pipe. Validate server launches before
    // opening storage or starting background work.
    #[cfg(windows)]
    let pipe_config = if std::env::args().any(|arg| arg == "--console" || arg == "--list-models") {
        None
    } else {
        match launch_context().and_then(evohime_core::PipeServerConfig::from_environment) {
            Ok(config) => Some(config),
            Err(error) => return Err(format!("launch context failed: {error}").into()),
        }
    };
    #[cfg(target_os = "linux")]
    let unix_pipe_config = {
        if !std::env::args().any(|arg| arg == "--cli-server") {
            return Err("Linux Core must be started through `eva`".into());
        }
        let paths = evohime_desktop_ipc::unix_runtime::UnixRuntimePaths::current()?;
        match evohime_core::UnixPipeServerConfig::bind(&paths).await? {
            Some(config) => Some(config),
            None => return Ok(()),
        }
    };
    let data_dir = evohime_core::get_data_directory();
    #[cfg(target_os = "linux")]
    prepare_linux_data_directory(&data_dir)?;
    let logs_dir = data_dir.join("logs");
    let logger = std::sync::Arc::new(evohime_core::StructuredLogger::open_dated(
        &logs_dir, "core",
    ));
    logger
        .write(
            "info",
            "core.log_layout",
            serde_json::json!({"layout": "dated", "logs_dir": logs_dir.display().to_string()}),
        )
        .ok();
    let _ = logger.write(
        "info",
        "core.startup.begin",
        serde_json::json!({"pid": std::process::id()}),
    );
    let record_phase = |phase: &str, elapsed: std::time::Duration| {
        let _ = logger.write(
            "info",
            "core.startup.phase",
            serde_json::json!({
                "pid": std::process::id(),
                "phase": phase,
                "elapsed_ms": elapsed.as_millis() as u64,
                "total_ms": startup_started.elapsed().as_millis() as u64,
            }),
        );
    };
    let storage_started = std::time::Instant::now();
    let journal = match evohime_core::EventJournal::open_with_startup_observer(
        data_dir.join("events.db"),
        record_phase,
    ) {
        Ok(journal) => journal,
        Err(error) => return Err(format!("storage failed: {error}").into()),
    };
    tracing::info!(
        elapsed_ms = storage_started.elapsed().as_millis() as u64,
        "core storage opened"
    );
    record_phase("storage_total", storage_started.elapsed());
    let recovery_started = std::time::Instant::now();
    let phase_started = std::time::Instant::now();
    let receipt_keys = std::sync::Arc::new(
        evohime_receipts::key_lifecycle::ReceiptKeyManager::new(&data_dir),
    );
    {
        let mut database = journal.database().lock().await;
        let keys_started = std::time::Instant::now();
        if let Err(error) = receipt_keys.startup_with_database(database.connection_mut()) {
            return Err(format!("receipt key lifecycle failed: {error}").into());
        }
        record_phase("receipt_keys", keys_started.elapsed());
        if let Err(error) = evohime_receipts::runtime::recover_database_with_observer(
            database.connection_mut(),
            record_phase,
        ) {
            tracing::error!("evohime-core receipt recovery failed: {error}");
            // Confirmed schema violations retain the existing read-only
            // recovery path. Unexpected database errors must stop startup.
            if !matches!(
                error,
                evohime_receipts::runtime::RuntimeError::Code("schema_violation")
            ) {
                return Err(format!("receipt recovery failed: {error}").into());
            }
        }
        let rotation_started = std::time::Instant::now();
        if receipt_keys.scheduled_rotation_due().unwrap_or(false) {
            let trusted = receipt_keys
                .load_history()
                .ok()
                .and_then(|items| {
                    items.first().map(|item| {
                        receipt_keys
                            .trusted_genesis(&item.new_key_id)
                            .unwrap_or(false)
                    })
                })
                .unwrap_or(false);
            if trusted {
                if let Err(error) = receipt_keys.rotate_with_database(
                    database.connection_mut(),
                    "scheduled",
                    "system",
                ) {
                    tracing::error!("scheduled receipt key rotation failed: {error}");
                } else {
                    let _ = receipt_keys.record_rotation_check();
                }
            } else {
                tracing::error!("scheduled receipt key rotation blocked: key.trust_required");
            }
        }
        record_phase("receipt_rotation", rotation_started.elapsed());
    }
    record_phase("receipt_recovery", phase_started.elapsed());
    let phase_started = std::time::Instant::now();
    journal
        .recover_and_reconcile_after_restart()
        .await
        .map_err(|e| format!("recovery failed: {e}"))?;
    record_phase("task_effects", phase_started.elapsed());
    let phase_started = std::time::Instant::now();
    journal
        .recover_grounded_research_sessions()
        .await
        .map_err(|e| format!("grounded research recovery failed: {e}"))?;
    record_phase("research", phase_started.elapsed());
    let phase_started = std::time::Instant::now();
    journal
        .recover_persistent_agent_registry()
        .await
        .map_err(|e| format!("persistent agent registry recovery failed: {e}"))?;
    record_phase("agents", phase_started.elapsed());
    let phase_started = std::time::Instant::now();
    journal
        .recover_execution_environment_profiles()
        .await
        .map_err(|e| format!("execution environment profile recovery failed: {e}"))?;
    record_phase("execution_profiles", phase_started.elapsed());
    let phase_started = std::time::Instant::now();
    journal
        .recover_model_provenance_on_startup()
        .await
        .map_err(|e| format!("model provenance recovery failed: {e}"))?;
    record_phase("model_provenance", phase_started.elapsed());
    let phase_started = std::time::Instant::now();
    journal
        .recover_continuation_runs()
        .await
        .map_err(|e| format!("continuation recovery failed: {e}"))?;
    record_phase("continuations", phase_started.elapsed());
    // Console commands may run alongside the server using the same journal.
    // They must never fence the server's active child checkpoints.
    if !std::env::args().any(|arg| arg == "--console" || arg == "--list-models") {
        journal
            .fence_interrupted_children()
            .await
            .map_err(|e| format!("child checkpoint recovery failed: {e}"))?;
    }
    let phase_started = std::time::Instant::now();
    journal
        .recover_retained_children()
        .await
        .map_err(|e| format!("retained child recovery failed: {e}"))?;
    record_phase("retained_children", phase_started.elapsed());
    let phase_started = std::time::Instant::now();
    journal
        .recover_analysis_kernels()
        .await
        .map_err(|e| format!("analysis-kernel recovery failed: {e}"))?;
    record_phase("analysis_kernels", phase_started.elapsed());
    let phase_started = std::time::Instant::now();
    journal
        .recover_durable_background_execution(evohime_core::task_memory::now_millis() as i64)
        .await
        .map_err(|e| format!("durable background execution recovery failed: {e}"))?;
    record_phase("durable_background", phase_started.elapsed());
    #[cfg(windows)]
    {
        let phase_started = std::time::Instant::now();
        let models_dir = data_dir.join("models");
        evohime_core::local_model_adaptation::recover_after_restart(&journal, &models_dir)
            .await
            .map_err(|e| format!("local model adaptation recovery failed: {e}"))?;
        record_phase("local_model_adaptation", phase_started.elapsed());
    }
    tracing::info!(
        elapsed_ms = recovery_started.elapsed().as_millis() as u64,
        "core durable recovery completed"
    );
    record_phase("durable_recovery", recovery_started.elapsed());
    let tool_setup_started = std::time::Instant::now();
    let _model_provenance_retention_task =
        evohime_core::spawn_model_provenance_retention(journal.clone());
    let heartbeat_task = spawn_heartbeat(data_dir.join("core-heartbeat"));
    let approval_gc_task = evohime_core::spawn_approval_gc(journal.clone(), receipt_keys.clone());
    let receipt_retention_task =
        evohime_core::spawn_receipt_retention(journal.clone(), receipt_keys.clone());
    // Этап 04.2: стартовый прогон ambient-retention выполняется внутри самой
    // задачи до первого ожидания, поэтому просроченные транскрипты исчезают
    // при запуске, а не через час.
    let ambient_retention_task = evohime_core::spawn_ambient_retention(journal.clone());
    let analysis_kernels =
        std::sync::Arc::new(tokio::sync::Mutex::new(std::collections::HashMap::new()));
    let kernel_host = std::sync::Arc::new(evohime_core::CoreKernelHost::new(
        journal.clone(),
        analysis_kernels.clone(),
    ));
    let mcp_servers = evohime_tool_runtime::mcp_server_registry::McpServerRegistry::default();
    {
        let database = journal.database().lock().await;
        match evohime_local_storage::mcp_server_store::list_servers(database.connection()) {
            Ok(servers) => {
                for server in servers {
                    let tools = match evohime_local_storage::mcp_server_store::list_tools(
                        database.connection(),
                        &server.server_id,
                    ) {
                        Ok(tools) => tools,
                        Err(error) => {
                            tracing::warn!(server_id = %server.server_id, error = %error, "failed to load MCP tool catalog");
                            continue;
                        }
                    };
                    let tools = tools
                        .into_iter()
                        .filter_map(|tool| {
                            serde_json::from_str(&tool.input_schema_json)
                                .ok()
                                .map(|input_schema| {
                                    evohime_tool_runtime::mcp_server_registry::McpToolDefinition {
                                        tool_name: tool.tool_name,
                                        title: tool.title,
                                        description: tool.description,
                                        input_schema,
                                        enabled: tool.enabled,
                                    }
                                })
                        })
                        .collect();
                    if let Err(error) = mcp_servers.replace(
                        evohime_tool_runtime::mcp_server_registry::McpServerDefinition {
                            server_id: server.server_id,
                            display_name: server.display_name,
                            endpoint: server.endpoint,
                            enabled: server.enabled,
                            tools,
                        },
                    ) {
                        tracing::warn!(error, "failed to register MCP server in runtime catalog");
                    }
                }
            }
            Err(error) => tracing::warn!(error = %error, "failed to load MCP server catalog"),
        }
    }
    let module_registry = evohime_core::module_registry::ModuleRegistry::new();
    let tools = evohime_tool_runtime::ToolRegistry::bootstrap()
        .with_kernel_host(kernel_host.clone())
        .with_mcp_servers(mcp_servers);
    #[cfg(windows)]
    let tools = {
        let desktop = module_registry.clone();
        tools.with_app_inspector(move |input| {
            let registry = desktop.clone();
            async move { registry.inspect_app(input).await }
        })
    };
    let tools = std::sync::Arc::new(tools);
    let _permission_audit_task =
        evohime_core::attach_permission_audit_sink(journal.clone(), &tools).await;
    evohime_core::permission_rules::apply_rules(tools.permissions(), &data_dir).await;
    if let Ok(exe_path) = std::env::current_exe() {
        if let Some(bin_dir) = exe_path.parent().map(std::path::Path::to_path_buf) {
            let assets_dir = bin_dir.join("assets").join("core-assets");
            let loaded_assets =
                evohime_core::core_assets::load_core_assets_or_fallback(&assets_dir, None);
            tracing::info!(?loaded_assets, "core-assets startup check");
            let registry_bg = module_registry.clone();
            tokio::spawn(async move {
                let attached = registry_bg.discover_and_attach_services(&bin_dir).await;
                tracing::info!(count = attached.len(), modules = ?attached, "isolated service modules attached");
            });
        }
    }
    tracing::info!(
        elapsed_ms = tool_setup_started.elapsed().as_millis() as u64,
        "core tool and asset setup completed"
    );
    record_phase("tools_and_assets", tool_setup_started.elapsed());
    let gateway_setup_started = std::time::Instant::now();
    let approvals = evohime_core::ApprovalCoordinator::default();
    let routing_approvals = evohime_core::RoutingApprovalRegistry::default();
    let mut model_config = match evohime_model_gateway::ModelGatewayConfig::from_env() {
        Ok(config) => Some(config),
        Err(error) => {
            // Keep Core available for local features, but preserve the cause:
            // otherwise catalog requests only report a misleading missing
            // provider route when the gateway configuration failed to load.
            tracing::error!(%error, "model gateway configuration could not be loaded");
            None
        }
    };
    if let (Some(config), Ok(hive_settings)) =
        (model_config.as_mut(), journal.hive_settings().await)
    {
        config.apply_hive_route_overrides(
            hive_settings.hive_provider_profile.as_deref(),
            hive_settings.hive_model.as_deref(),
        );
        config.apply_hive_fallback_route_overrides(
            hive_settings.hive_fallback_provider_profile.as_deref(),
            hive_settings.hive_fallback_model.as_deref(),
        );
        config.apply_hive_route_limits(
            "hive",
            hive_settings.hive_provider_limits,
            hive_settings.hive_daily_token_quota,
            hive_settings.hive_quota_reset_utc_midnight,
        );
        config.apply_hive_route_limits(
            "hive_fallback",
            hive_settings.hive_fallback_provider_limits,
            hive_settings.hive_fallback_daily_token_quota,
            hive_settings.hive_fallback_quota_reset_utc_midnight,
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
    let model_snapshot = model_config.as_ref().and_then(|config| {
        config
            .routes
            .get(&config.default_route)
            .map(|route| evohime_core::ModelConfigSnapshot {
                provider: route.provider.as_str().to_string(),
                route: config.default_route.clone(),
                model: route.literouter.model.clone(),
                configured: route.configured(),
            })
    });
    let gateway_config = model_config.clone();
    let revoked_bindings = std::env::var("MODEL_PROVIDER_REVOKED_CREDENTIAL_BINDINGS")
        .ok()
        .map(|value| {
            value
                .split(',')
                .take(128)
                .map(str::trim)
                .filter(|binding| !binding.is_empty())
                .map(str::to_owned)
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    if !revoked_bindings.is_empty() {
        let mut deleted_scopes = 0u32;
        let database = journal.database().lock().await;
        for binding in &revoked_bindings {
            match evohime_local_storage::free_access_evidence_store::delete_credential_scope(
                database.connection(),
                binding,
            ) {
                Ok(deleted) => deleted_scopes = deleted_scopes.saturating_add(deleted),
                Err(error) => {
                    return Err(
                        format!("revoked credential evidence cleanup failed: {error}").into(),
                    );
                }
            }
        }
        tracing::info!(
            deleted_scopes,
            "revoked credential evidence cleanup completed"
        );
    }
    let provider_catalog_cache =
        evohime_core::free_provider_reliability_routing::new_provider_catalog_cache();
    let free_access_evidence_cache =
        evohime_core::free_provider_reliability_routing::new_free_access_evidence_cache();
    let free_access_probe_guard =
        std::sync::Arc::new(evohime_core::free_access_probe::FreeAccessProbeGuard::default());
    let free_access_probe_cancellation = tokio_util::sync::CancellationToken::new();
    let free_access_probe_policy = std::env::var("MODEL_PROVIDER_FREE_ACCESS_PROBE_POLICY")
        .map(|value| evohime_core::free_access_probe::FreeAccessProbePolicy::parse(&value))
        .unwrap_or_default();
    let free_access_probe_consent_binding =
        std::env::var("MODEL_PROVIDER_FREE_ACCESS_PROBE_CONSENT_BINDING").ok();
    let free_access_routing_mode = std::env::var("MODEL_FREE_ACCESS_ROUTING_MODE")
        .map(|value| evohime_core::free_access_probe::FreeAccessRoutingMode::parse(&value))
        .unwrap_or_default();
    let allow_paid_free_fallback = std::env::var("MODEL_FREE_ACCESS_ALLOW_PAID_FALLBACK")
        .is_ok_and(|value| value.eq_ignore_ascii_case("true"));
    let free_access_probe_coordinator = gateway_config.clone().map(|config| {
        evohime_core::free_access_probe::FreeAccessProbeCoordinator::new(
            config,
            journal.clone(),
            free_access_evidence_cache.clone(),
            free_access_probe_guard.clone(),
            free_access_probe_policy,
            free_access_probe_consent_binding,
            free_access_probe_cancellation.clone(),
        )
    });
    let provider_catalog_preflight = gateway_config.clone().map(|config| {
        std::sync::Arc::new(
            evohime_core::free_provider_reliability_routing::ProviderCatalogRoutePreflight::new(
                config,
                provider_catalog_cache.clone(),
            )
            .with_quota_journal(journal.clone())
            .with_free_access_policy(
                free_access_routing_mode,
                allow_paid_free_fallback,
                free_access_probe_coordinator.clone(),
                free_access_evidence_cache.clone(),
            ),
        )
    });
    // One selection shared by the agent and the IPC bridge: the shell changes
    // it, the next request picks it up without a Core restart.
    let selected_model = evohime_core::SelectedModel::default();
    let selected_codex_model = evohime_core::SelectedCodexModel::default();
    selected_codex_model.set(&std::env::var("CODEX_MODEL").unwrap_or_default());
    // Один реестр проактивности на процесс: производитель предложений внутри
    // агента и мост, отвечающий на клик, обязаны считать один и тот же
    // потолок. Координатор подключается ниже — он рождается позже агента.
    let proactivity = evohime_core::ambient_registry::AmbientProactivityRegistry::default();
    proactivity.set_data_dir(data_dir.clone()).await;
    proactivity
        .attach_module_registry(module_registry.clone())
        .await;
    let workflow_state = std::sync::Arc::new(evohime_core::WorkflowRuntimeState::new());
    let mut shared_gateway: Option<evohime_core::SharedModelGateway> = None;
    let executor = model_config
        .and_then(|config| evohime_model_gateway::ModelGateway::from_config(&config).ok())
        .map(|gateway| {
            let gateway = match provider_catalog_preflight.as_ref() {
                Some(preflight) => gateway.with_route_preflight(preflight.clone()),
                None => gateway,
            };
            let gateway_arc = std::sync::Arc::new(gateway);
            let slot =
                std::sync::Arc::new(std::sync::RwLock::new(std::sync::Arc::clone(&gateway_arc)));
            shared_gateway = Some(std::sync::Arc::clone(&slot));
            std::sync::Arc::new(
                evohime_core::ToolAgent::new_with_approvals(
                    gateway_arc,
                    tools.clone(),
                    approvals.clone(),
                )
                .with_shared_gateway(slot)
                .with_journal(journal.clone())
                .with_receipt_keys(receipt_keys.clone())
                .with_routing_approvals(routing_approvals.clone())
                .with_proactivity(proactivity.clone())
                .with_workflow_runtime_state(workflow_state.clone())
                .with_module_registry(module_registry.clone())
                .with_selected_model(selected_model.clone())
                .with_selected_codex_model(selected_codex_model.clone()),
            ) as std::sync::Arc<dyn evohime_core::TaskExecutor>
        });
    #[cfg(windows)]
    if std::env::args().any(|arg| arg == "--list-models") {
        list_console_models(gateway_config).await?;
        heartbeat_task.abort();
        approval_gc_task.abort();
        receipt_retention_task.abort();
        ambient_retention_task.abort();
        return Ok(());
    }
    #[cfg(windows)]
    if let Some(request) = console_review_request()? {
        run_console_review(request, gateway_config).await?;
        heartbeat_task.abort();
        approval_gc_task.abort();
        receipt_retention_task.abort();
        ambient_retention_task.abort();
        return Ok(());
    }
    #[cfg(windows)]
    if let Some((prompt, workspace_root, approve_writes)) = console_request()? {
        let Some(executor) = executor else {
            return Err("console: модель не настроена; проверьте .env".into());
        };
        let (coordinator, mut events) =
            evohime_core::TaskCoordinator::new_with_journal(256, Some(executor), journal);
        coordinator
            .attach_module_registry(module_registry.clone())
            .await;
        coordinator
            .attach_routing_approvals(routing_approvals.clone())
            .await;
        let task_id = uuid::Uuid::new_v4().to_string();
        if let Err(error) = coordinator
            .dispatch(evohime_core::CoreCommand::StartTask {
                task_id: task_id.clone(),
                prompt,
                workspace_root: Some(workspace_root),
                hive_project_root: None,
                hive_project_id: None,
                preferred_route_hint: None,
                conversation: None,
                goal_id: None,
                session_binding: None,
            })
            .await
        {
            return Err(format!("console: не удалось запустить задачу: {error}").into());
        }
        while let Ok(event) = events.recv().await {
            let finished = matches!(
                &event,
                evohime_core::CoreEvent::TaskCompleted { .. }
                    | evohime_core::CoreEvent::TaskFailed { .. }
                    | evohime_core::CoreEvent::TaskStopped { .. }
            );
            print_console_event(&event);
            if let evohime_core::CoreEvent::ApprovalRequired { approval_id, .. } = &event {
                let granted = approve_writes;
                if let Ok(approval_id) = uuid::Uuid::parse_str(approval_id) {
                    let _ = tools.permissions().resolve(approval_id, granted).await;
                    let _ = approvals.resolve(approval_id, granted).await;
                    console_line!(
                        "{} approval: {}",
                        if granted { "✓" } else { "✕" },
                        if granted {
                            "разрешено"
                        } else {
                            "отклонено"
                        }
                    );
                }
            }
            if finished {
                break;
            }
        }
        heartbeat_task.abort();
        approval_gc_task.abort();
        receipt_retention_task.abort();
        ambient_retention_task.abort();
        return Ok(());
    }
    tracing::info!(
        elapsed_ms = gateway_setup_started.elapsed().as_millis() as u64,
        "core model gateway setup completed"
    );
    record_phase("model_gateway", gateway_setup_started.elapsed());
    let coordinator_setup_started = std::time::Instant::now();
    let (coordinator, _events) =
        evohime_core::TaskCoordinator::new_with_journal(256, executor, journal.clone());
    coordinator
        .attach_module_registry(module_registry.clone())
        .await;
    coordinator
        .attach_routing_approvals(routing_approvals)
        .await;
    coordinator.attach_kernel_host(kernel_host).await;
    match coordinator.resume_reconciled_tasks(&journal).await {
        Ok(resumed) if resumed > 0 => tracing::info!(resumed, "resumed reconciled tasks"),
        Ok(_) => {}
        Err(error) => tracing::warn!(%error, "task recovery failed"),
    }
    #[cfg(windows)]
    let host_resource_sampler = {
        let sampler_coordinator = coordinator.clone();
        tokio::spawn(async move {
            loop {
                let snapshot =
                    evohime_core::host_resource_telemetry::collect_windows_host_snapshot().await;
                let now_ms = chrono::Utc::now().timestamp_millis();
                if let Err(error) = sampler_coordinator
                    .record_host_resource_snapshot(snapshot, now_ms)
                    .await
                {
                    tracing::debug!(%error, "host resource telemetry sample rejected");
                }
                // Leave headroom for the renderer's two-second snapshot poll
                // inside the telemetry policy's five-second freshness window.
                tokio::time::sleep(std::time::Duration::from_secs(2)).await;
            }
        })
    };
    proactivity.attach_coordinator(coordinator.clone()).await;
    let workspace_index_maintenance_task =
        evohime_core::spawn_workspace_index_maintenance(journal.clone(), coordinator.clone());
    if !coordinator.recover_memory_extractions().await {
        tracing::warn!("memory extraction recovery could not acquire a background slot");
    }
    match evohime_core::goal::GoalRuntime::new(journal.clone())
        .reconcile_hive_goals_on_startup()
        .await
    {
        Ok(blocked) if blocked > 0 => {
            tracing::info!(
                blocked,
                "blocked hive goals without a running continuation on startup"
            );
        }
        Ok(_) => {}
        Err(error) => {
            tracing::warn!(error = %error, "failed to reconcile hive goals on startup");
        }
    }
    let background_journal = journal.clone();
    let observation_proxy =
        std::sync::Arc::new(evohime_core::external_pulse::ExternalHiveObservationProxy::new());
    tracing::info!(
        elapsed_ms = coordinator_setup_started.elapsed().as_millis() as u64,
        "core coordinator setup completed"
    );
    record_phase("coordinator", coordinator_setup_started.elapsed());
    let bridge_setup_started = std::time::Instant::now();
    let mut bridge = evohime_core::IpcBridge::with_coordinator_and_approvals(
        journal,
        coordinator,
        approvals,
        tools,
        model_snapshot,
        gateway_config,
    )
    .with_selected_model(selected_model)
    .with_selected_codex_model(selected_codex_model)
    .with_analysis_kernels(analysis_kernels)
    .with_external_observation_proxy(observation_proxy)
    .with_proactivity(proactivity)
    .with_workflow_runtime_state(workflow_state)
    .with_provider_catalog_cache(provider_catalog_cache)
    .with_free_access_evidence_cache(free_access_evidence_cache)
    .with_free_access_probe_guard(free_access_probe_guard)
    .with_free_access_probe_cancellation(free_access_probe_cancellation.clone())
    .with_ambient_data_dir(data_dir.clone())
    .with_module_registry(module_registry.clone());
    if let Some(slot) = shared_gateway {
        bridge = bridge.with_shared_gateway(slot);
    }
    let phase_started = std::time::Instant::now();
    {
        let recovered =
            evohime_core::image_generation::ImageGenerationRuntime::recover_durable_jobs(
                &bridge.journal(),
            )
            .await
            .map_err(|error| format!("image generation recovery failed: {}", error.code()))?;
        tracing::info!(
            recovered,
            "image generation recovery completed before IPC startup"
        );
        // Каталоги обмена переживают аварию Core: подчищаем всё, что старше
        // часа, чтобы брошенные картинки не лежали на диске.
        evohime_core::image_generation::prune_media_spool(std::time::Duration::from_secs(3600));
    }
    record_phase("image_recovery", phase_started.elapsed());
    let phase_started = std::time::Instant::now();
    let workflow_recovery = bridge
        .recover_workflow_runs_on_startup()
        .await
        .map_err(|error| format!("workflow run recovery failed: {error}"))?;
    tracing::info!(
        interrupted_runs = workflow_recovery.interrupted_runs.len(),
        unknown_attempts = workflow_recovery.unknown_attempts.len(),
        "workflow recovery completed before IPC startup"
    );
    record_phase("workflow_recovery", phase_started.elapsed());
    let phase_started = std::time::Instant::now();
    let recovered_provider_catalogs = bridge.hydrate_provider_catalog_snapshots().await;
    record_phase("provider_catalogs", phase_started.elapsed());
    let phase_started = std::time::Instant::now();
    let recovered_free_access_evidence = bridge.hydrate_free_access_evidence().await;
    record_phase("free_access_evidence", phase_started.elapsed());
    tracing::info!(
        recovered = recovered_provider_catalogs,
        "provider catalog recovery completed before IPC startup"
    );
    tracing::info!(
        recovered = recovered_free_access_evidence,
        "free access evidence recovery completed before IPC startup"
    );
    // План 08-2: bounded core_start ledger event, затем reconciliation
    // незавершённых typed actions по dispatch marker в run_effects. Должно
    // идти после конструирования bridge — именно оно фиксирует
    // core_instance_id, который этот Core будет ставить на каждый EventEnvelope.
    let phase_started = std::time::Instant::now();
    if let Err(error) = bridge
        .journal()
        .record_ledger_core_start(bridge.core_instance_id())
        .await
    {
        tracing::error!("evohime-core ledger core_start failed: {error}");
    }
    if let Err(error) = bridge.journal().reconcile_ledger_on_startup().await {
        tracing::error!("evohime-core ledger reconciliation failed: {error}");
    }
    record_phase("ledger_reconciliation", phase_started.elapsed());
    record_phase("ipc_bridge", bridge_setup_started.elapsed());
    tracing::info!(
        elapsed_ms = bridge_setup_started.elapsed().as_millis() as u64,
        "core IPC bridge recovery completed"
    );
    tracing::info!(
        elapsed_ms = recovery_started.elapsed().as_millis() as u64,
        total_ms = startup_started.elapsed().as_millis() as u64,
        "core initialization completed before IPC startup"
    );
    #[cfg(windows)]
    let pipe_config = pipe_config.ok_or("pipe configuration missing for a server launch")?;
    #[cfg(windows)]
    {
        let phase_started = std::time::Instant::now();
        if let Err(error) = probe_supervisor(pipe_config.context()).await {
            tracing::error!("evohime-core supervisor lifecycle probe failed: {error}");
        }
        record_phase("supervisor_probe", phase_started.elapsed());
    }
    #[cfg(windows)]
    let authenticated = pipe_config.context().is_authenticated();
    #[cfg(target_os = "linux")]
    let unix_pipe_config = unix_pipe_config.ok_or("Linux IPC configuration is missing")?;
    #[cfg(target_os = "linux")]
    let authenticated = unix_pipe_config.context().is_authenticated();
    let _ = logger.write(
        "info",
        "core.started",
        serde_json::json!({
            "protocol_major": 1,
            "protocol_minor": 0,
            "pid": std::process::id(),
            "startup_elapsed_ms": startup_started.elapsed().as_millis() as u64,
            "authenticated": authenticated,
            "platform": if cfg!(target_os = "linux") { "linux" } else { "windows" },
        }),
    );
    // Log retention is best-effort filesystem maintenance, not part of recovery.
    // Keep synchronous directory traversal off the async IPC startup path.
    let _log_retention_task = tokio::task::spawn_blocking(move || {
        evohime_core::prune_old_logs(&logs_dir, evohime_core::now_unix_millis());
    });
    let bridge = std::sync::Arc::new(bridge);
    let event_trigger_bridge = std::sync::Arc::clone(&bridge);
    let event_trigger_cancellation = tokio_util::sync::CancellationToken::new();
    let event_trigger_task_cancellation = event_trigger_cancellation.clone();
    let event_trigger_source_task = tokio::spawn(async move {
        event_trigger_bridge
            .run_event_trigger_event_source(event_trigger_task_cancellation)
            .await;
    });
    let scheduler_bridge = std::sync::Arc::clone(&bridge);
    let automation_scheduler_task = tokio::spawn(async move {
        loop {
            scheduler_bridge.poll_automation_schedules().await;
            tokio::time::sleep(std::time::Duration::from_secs(1)).await;
        }
    });
    let free_access_probe_task = free_access_probe_coordinator
        .clone()
        .map(|coordinator| tokio::spawn(coordinator.run_periodic()));
    let adaptation_scheduler_bridge = std::sync::Arc::clone(&bridge);
    let durable_background_task = tokio::spawn(async move {
        let mut next_adaptation_dispatch =
            tokio::time::Instant::now() + std::time::Duration::from_secs(15);
        loop {
            if let Err(error) = background_journal
                .poll_durable_background_execution(evohime_core::task_memory::now_millis() as i64)
                .await
            {
                tracing::warn!(%error, "durable background execution poll failed");
            }
            if tokio::time::Instant::now() >= next_adaptation_dispatch {
                if let Err(error) = adaptation_scheduler_bridge
                    .dispatch_next_waiting_adaptation()
                    .await
                {
                    tracing::warn!(%error, "local model adaptation queue dispatch failed");
                }
                next_adaptation_dispatch =
                    tokio::time::Instant::now() + std::time::Duration::from_secs(15);
            }
            tokio::time::sleep(std::time::Duration::from_secs(1)).await;
        }
    });
    // All owned background tasks are aborted below after a normal IPC stop or
    // Ctrl+C. Returning the error lets the runtime thread unwind first, so
    // journal/logger guards can release their resources before main reports
    // the failure to its launcher.
    #[cfg(windows)]
    let result = {
        let listener_bridge = std::sync::Arc::clone(&bridge);
        let listener_context = pipe_config.context().clone();
        let listener_logger = std::sync::Arc::clone(&logger);
        tokio::select! {
            result = evohime_core::run_windows_pipe(pipe_config, bridge, logger) => result,
            signal = tokio::signal::ctrl_c() => {
                signal.map_err(|error| format!("Ctrl+C handler failed: {error}"))?;
                tracing::info!("evohime-core shutdown requested");
                Ok(())
            },
            _result = async move {
                loop {
                    match evohime_core::run_windows_listener_pipe(listener_context.clone(), std::sync::Arc::clone(&listener_bridge), std::sync::Arc::clone(&listener_logger)).await {
                        Ok(()) => {}
                        Err(error) => {
                            tracing::error!("evohime-core listener pipe restarted: {error}");
                            tokio::time::sleep(std::time::Duration::from_secs(1)).await;
                        }
                    }
                }
            } => {
                Err("listener supervision unexpectedly stopped".into())
            },
        }
    };
    #[cfg(target_os = "linux")]
    let result = tokio::select! {
        result = evohime_core::run_unix_pipe(unix_pipe_config, bridge, logger) => result,
        signal = tokio::signal::ctrl_c() => {
            signal.map_err(|error| format!("Ctrl+C handler failed: {error}"))?;
            tracing::info!("evohime-core shutdown requested");
            Ok(())
        },
    };
    event_trigger_cancellation.cancel();
    let _ = event_trigger_source_task.await;
    free_access_probe_cancellation.cancel();
    result.map_err(|error| format!("core failed: {error}"))?;
    #[cfg(windows)]
    host_resource_sampler.abort();
    heartbeat_task.abort();
    automation_scheduler_task.abort();
    if let Some(task) = free_access_probe_task {
        task.abort();
    }
    durable_background_task.abort();
    approval_gc_task.abort();
    receipt_retention_task.abort();
    ambient_retention_task.abort();
    workspace_index_maintenance_task.abort();
    Ok(())
}

#[cfg(any(windows, target_os = "linux"))]
fn handle_fatal_error(error: Box<dyn std::error::Error + Send + Sync>) -> ExitCode {
    tracing::error!("evohime-core terminated after fatal error: {error}");
    ExitCode::from(1)
}

#[cfg(windows)]
async fn probe_supervisor(
    context: &evohime_desktop_ipc::session::LaunchContext,
) -> Result<(), Box<dyn std::error::Error>> {
    use evohime_desktop_ipc::session::SessionSecret;
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
    use tokio::net::windows::named_pipe::ClientOptions;

    let pipe = context
        .supervisor_pipe_name
        .as_deref()
        .ok_or("supervisor channel unavailable")?;
    let secret = context
        .supervisor_secret
        .as_ref()
        .ok_or("supervisor secret unavailable")?;
    let client_id = format!("core-{}", std::process::id());
    let client = ClientOptions::new().open(pipe)?;
    let mut channel = BufReader::new(client);
    let mut line = Vec::new();
    channel.read_until(b'\n', &mut line).await?;
    let challenge: serde_json::Value = serde_json::from_slice(&line)?;
    let nonce = challenge
        .get("nonce")
        .and_then(serde_json::Value::as_str)
        .ok_or("supervisor nonce missing")?;
    let proof = SessionSecret::parse(secret.expose())?.proof("core", &client_id, nonce);
    let user_sid = evohime_desktop_ipc::windows_security::current_user_sid()?;
    let logon_session = evohime_desktop_ipc::windows_security::current_logon_session()?;
    let request = serde_json::json!({
        "client_id": client_id,
        "client_role": "core",
        "nonce": nonce,
        "proof": proof,
        "peer": {"user_sid": user_sid, "logon_session": logon_session},
    });
    channel
        .get_mut()
        .write_all(serde_json::to_string(&request)?.as_bytes())
        .await?;
    channel.get_mut().write_all(b"\n").await?;
    line.clear();
    channel.read_until(b'\n', &mut line).await?;
    let authenticated: serde_json::Value = serde_json::from_slice(&line)?;
    if authenticated.get("authenticated") != Some(&serde_json::Value::Bool(true)) {
        return Err("supervisor rejected Core authentication".into());
    }
    channel.get_mut().write_all(b"{\"op\":\"probe\"}\n").await?;
    line.clear();
    channel.read_until(b'\n', &mut line).await?;
    let response: serde_json::Value = serde_json::from_slice(&line)?;
    if response.get("accepted") != Some(&serde_json::Value::Bool(true)) {
        return Err("supervisor probe was rejected".into());
    }
    Ok(())
}

#[cfg(any(windows, target_os = "linux"))]
fn spawn_heartbeat(path: std::path::PathBuf) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        loop {
            let payload = format!("{}\n", heartbeat_timestamp());
            let _ = std::fs::write(&path, payload);
            tokio::time::sleep(std::time::Duration::from_secs(1)).await;
        }
    })
}

#[cfg(any(windows, target_os = "linux"))]
fn heartbeat_timestamp() -> u128 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis()
}

#[cfg(windows)]
type ConsoleRequest =
    Result<Option<(String, std::path::PathBuf, bool)>, Box<dyn std::error::Error + Send + Sync>>;

#[cfg(windows)]
fn console_request() -> ConsoleRequest {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if !args.iter().any(|arg| arg == "--console") {
        return Ok(None);
    }
    let mut workspace = match std::env::current_dir() {
        Ok(path) => path,
        Err(error) => {
            tracing::warn!(%error, "current directory unavailable; using portable workspace");
            std::path::PathBuf::from(".")
        }
    };
    let mut prompt_parts = Vec::new();
    let mut approve_writes = false;
    let mut index = 0;
    while index < args.len() {
        match args[index].as_str() {
            "--workspace" => {
                if let Some(value) = args.get(index + 1) {
                    workspace = std::path::PathBuf::from(value);
                    index += 1;
                }
            }
            "--prompt" => {
                if let Some(value) = args.get(index + 1) {
                    prompt_parts.push(value.clone());
                    index += 1;
                }
            }
            "--console" => {}
            "--approve-writes" => approve_writes = true,
            "--" => {
                prompt_parts.extend(args.iter().skip(index + 1).cloned());
                break;
            }
            value if !value.starts_with('-') => prompt_parts.push(value.to_string()),
            _ => {}
        }
        index += 1;
    }
    let prompt = prompt_parts.join(" ").trim().to_string();
    if prompt.is_empty() {
        tracing::error!(
            "Использование: evohime-core.exe --console --workspace <path> --prompt <текст>"
        );
        return Err("console prompt is required".into());
    }
    Ok(Some((prompt, workspace, approve_writes)))
}

/// Каталог моделей провайдера. Без него имена моделей для ревью пришлось бы
/// угадывать, а ключ провайдера в консоль не попадает и попасть не должен.
#[cfg(windows)]
async fn list_console_models(
    gateway_config: Option<evohime_model_gateway::ModelGatewayConfig>,
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let Some(config) = gateway_config else {
        tracing::error!("evohime-core console: модель не настроена; проверьте .env");
        return Err("console: модель не настроена; проверьте .env".into());
    };
    let Some(route) = config.routes.get(&config.default_route) else {
        tracing::error!("evohime-core console: маршрут по умолчанию не найден");
        return Err("console: маршрут по умолчанию не найден".into());
    };
    match evohime_model_gateway::fetch_model_catalog(route).await {
        Ok(models) => {
            for model in models {
                console_line!(
                    "{}{}",
                    model.id,
                    model
                        .context_tokens
                        .map(|tokens| format!("  (окно {tokens})"))
                        .unwrap_or_default()
                );
            }
        }
        Err(error) => {
            tracing::error!("evohime-core console: каталог не получен: {error}");
            return Err(format!("console: каталог не получен: {error}").into());
        }
    }
    Ok(())
}

/// Прогон ревью плана и правки по нему без оболочки.
///
/// Тот же код, что ходит через IPC, но без protobuf и без UI: это единственный
/// способ увидеть весь путь целиком в логе, когда проверять нужно ядро, а не
/// панель.
#[cfg(windows)]
struct ConsoleReview {
    plan: std::path::PathBuf,
    reviewers: Vec<String>,
    synthesis: String,
    revise: bool,
    out: Option<std::path::PathBuf>,
}

#[cfg(windows)]
fn console_review_request(
) -> Result<Option<ConsoleReview>, Box<dyn std::error::Error + Send + Sync>> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if !args.iter().any(|arg| arg == "--console") {
        return Ok(None);
    }
    let value = |name: &str| -> Option<String> {
        args.iter()
            .position(|arg| arg == name)
            .and_then(|index| args.get(index + 1))
            .cloned()
    };
    let Some(plan) = value("--review-plan") else {
        return Ok(None);
    };
    let reviewers: Vec<String> = value("--reviewers")
        .unwrap_or_default()
        .split(',')
        .map(|model| model.trim().to_string())
        .filter(|model| !model.is_empty())
        .collect();
    let synthesis = value("--synthesis").unwrap_or_default();
    if reviewers.len() < evohime_core::plan_review::MIN_REVIEWERS || synthesis.is_empty() {
        tracing::error!(
            "Использование: evohime-core.exe --console --review-plan <план.md> --reviewers <модель1,модель2> --synthesis <модель> [--revise] [--out <файл.md>]"
        );
        return Err("review plan requires at least two reviewers and a synthesis model".into());
    }
    Ok(Some(ConsoleReview {
        plan: std::path::PathBuf::from(plan),
        reviewers,
        synthesis,
        revise: args.iter().any(|arg| arg == "--revise"),
        out: value("--out").map(std::path::PathBuf::from),
    }))
}

#[cfg(windows)]
async fn run_console_review(
    request: ConsoleReview,
    gateway_config: Option<evohime_model_gateway::ModelGatewayConfig>,
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let Some(config) = gateway_config else {
        tracing::error!("evohime-core console: модель не настроена; проверьте .env");
        return Err("console: модель не настроена; проверьте .env".into());
    };
    let gateway = match evohime_model_gateway::ModelGateway::from_config(&config) {
        Ok(gateway) => std::sync::Arc::new(gateway),
        Err(error) => {
            tracing::error!("evohime-core console: провайдер не поднялся: {error}");
            return Err(format!("console: провайдер не поднялся: {error}").into());
        }
    };
    let source = match std::fs::read_to_string(&request.plan) {
        Ok(source) => source,
        Err(error) => {
            tracing::error!("evohime-core console: план не прочитан: {error}");
            return Err(format!("console: план не прочитан: {error}").into());
        }
    };
    let file_name = request
        .plan
        .file_name()
        .map(|name| name.to_string_lossy().to_string())
        .unwrap_or_else(|| "plan.md".to_string());
    // Консольный прогон читает соседние планы так же, как IPC: иначе проверить
    // правку с контекстом можно было бы только через UI.
    let plan_path = request.plan.to_string_lossy().to_string();
    let context_documents =
        evohime_core::plan_context::read_linked_plans(std::slice::from_ref(&plan_path), &source)
            .await;
    let started = std::time::Instant::now();
    console_line!(
        "план: {} ({} байт); рецензенты: {}; синтез: {}; соседних планов: {}",
        file_name,
        source.len(),
        request.reviewers.join(", "),
        request.synthesis,
        context_documents.len()
    );

    let review = evohime_core::plan_review::ReviewRequest {
        review_id: format!("review-{}", uuid::Uuid::new_v4()),
        file_name: file_name.clone(),
        file_names: vec![file_name.clone()],
        source_markdown: source.clone(),
        reviewer_models: request.reviewers.clone(),
        synthesis_model: request.synthesis.clone(),
        context_documents: context_documents.clone(),
    };
    let clock = started;
    let review_result = evohime_core::plan_review::run_review_with_progress(
        std::sync::Arc::clone(&gateway),
        review,
        tokio_util::sync::CancellationToken::new(),
        std::sync::Arc::new(move |progress: evohime_core::plan_review::ReviewProgress| {
            console_line!(
                "[{:>6.1}s] review.progress {} {} {}/{} {}",
                clock.elapsed().as_secs_f32(),
                progress.stage,
                progress.status,
                progress.completed,
                progress.total,
                progress.model.as_deref().unwrap_or("")
            );
        }),
    )
    .await;
    let review_result = match review_result {
        Ok(result) => result,
        Err(error) => {
            tracing::error!(
                "[{:>6.1}s] ✕ ревью не удалось: {error}",
                started.elapsed().as_secs_f32()
            );
            return Err(format!("console: ревью не удалось: {error}").into());
        }
    };
    console_line!(
        "[{:>6.1}s] ✓ ревью готово: {} байт итога",
        started.elapsed().as_secs_f32(),
        review_result.final_markdown.len()
    );
    if !request.revise {
        console_line!("\n{}", review_result.final_markdown);
        return Ok(());
    }

    let revision = evohime_core::plan_review::RevisionRequest {
        revision_id: format!("revision-{}", uuid::Uuid::new_v4()),
        review_id: review_result.review_id.clone(),
        file_name: file_name.clone(),
        source_markdown: source.clone(),
        // Тот же срез, что делает IPC: провенанс ревью не должен попасть в план.
        review_markdown: review_result
            .final_markdown
            .split_once("\n---\n\n")
            .map_or(review_result.final_markdown.clone(), |(_, body)| {
                body.to_string()
            }),
        model: request.synthesis.clone(),
        context_documents,
    };
    let clock = started;
    let revised = evohime_core::plan_review::run_revision(
        gateway,
        revision,
        tokio_util::sync::CancellationToken::new(),
        std::sync::Arc::new(
            move |progress: evohime_core::plan_review::RevisionProgress| {
                console_line!(
                    "[{:>6.1}s] revision.progress {} {}",
                    clock.elapsed().as_secs_f32(),
                    progress.status,
                    progress.model
                );
            },
        ),
    )
    .await;
    let revised = match revised {
        Ok(result) => result,
        Err(error) => {
            tracing::error!(
                "[{:>6.1}s] ✕ правка не удалась: {error}",
                started.elapsed().as_secs_f32()
            );
            return Err(format!("console: правка не удалась: {error}").into());
        }
    };
    console_line!(
        "[{:>6.1}s] ✓ план исправлен: было {} байт, стало {}",
        started.elapsed().as_secs_f32(),
        source.len(),
        revised.revised_markdown.len()
    );
    if revised.revised_markdown.len() * 2 < source.len() {
        tracing::error!(
            "⚠ исправленный план более чем вдвое короче исходного — вероятен обрыв ответа"
        );
    }
    match request.out {
        Some(destination) => {
            if destination.extension().and_then(|value| value.to_str()) != Some("md") {
                tracing::error!("evohime-core console: --out принимает только .md");
                return Err("console: --out принимает только .md".into());
            }
            if let Err(error) = std::fs::write(&destination, &revised.revised_markdown) {
                tracing::error!("evohime-core console: план не записан: {error}");
                return Err(format!("console: план не записан: {error}").into());
            }
            console_line!("записано: {}", destination.display());
        }
        None => console_line!("\n{}", revised.revised_markdown),
    }
    Ok(())
}

#[cfg(windows)]
fn print_console_event(event: &evohime_core::CoreEvent) {
    match event {
        evohime_core::CoreEvent::ModelContext {
            workspace_path,
            model,
            tools,
            estimated_tokens,
            context_limit_tokens,
            ..
        } => console_line!(
            "Контекст: модель={model}; workspace={workspace_path}; инструментов={}; токены={estimated_tokens}/{context_limit_tokens}",
            tools.len()
        ),
        evohime_core::CoreEvent::ModelTrace {
            phase,
            iteration,
            model,
            route,
            tool_call_count,
            latency_ms,
            ..
        } => console_line!(
            "model.trace {phase}: iteration={iteration}; model={model}; route={}; tool_calls={tool_call_count}; latency_ms={}",
            route.as_deref().unwrap_or("—"),
            latency_ms.map_or_else(|| "—".into(), |value| value.to_string())
        ),
        evohime_core::CoreEvent::RoutingTrace { trace, .. } => console_line!(
            "routing.terminal: route={} status={:?} fallback={}",
            trace.selected_route.as_deref().unwrap_or("—"),
            trace.terminal_status,
            trace.fallback_count
        ),
        evohime_core::CoreEvent::PendingRoutingApproval { route_id, expires_at_ms, .. } => console_line!(
            "routing.pending_approval: route={route_id} expires_at_ms={expires_at_ms}"
        ),
        evohime_core::CoreEvent::TaskStarted { task_id, .. } => console_line!("\nЗадача начата: {task_id}"),
        evohime_core::CoreEvent::AssistantDelta { content, .. } => print!("{content}"),
        evohime_core::CoreEvent::ToolStarted { tool_name, .. } => {
            console_line!("\n→ tool.started {tool_name}")
        }
        evohime_core::CoreEvent::ToolOutput {
            tool_name, output, ..
        } => console_line!("← tool.output {tool_name}\n{output}"),
        evohime_core::CoreEvent::ApprovalRequired {
            tool_name, permission, ..
        } => console_line!("⚠ approval.required {tool_name}: {permission}"),
        evohime_core::CoreEvent::TaskCompleted { final_message, .. } => {
            console_line!("\n\n✓ Задача завершена\n{final_message}")
        }
        evohime_core::CoreEvent::TaskFailed { error, .. } => console_line!("\n\n✕ Задача завершена с ошибкой\n{error}"),
        evohime_core::CoreEvent::TaskStopped { .. } => console_line!("\n\n■ Задача остановлена"),
        evohime_core::CoreEvent::EventPersistenceFailed { source, error } => console_line!(
            "\n⚠ Ошибка обязательной записи событий ({source}): {error}"
        ),
        evohime_core::CoreEvent::MemoryExtractionDiagnostic {
            stage,
            status,
            reason_code,
            ..
        } => console_line!(
            "memory.extraction {stage}: {status}{}",
            reason_code
                .as_deref()
                .map(|code| format!(" ({code})"))
                .unwrap_or_default()
        ),
        evohime_core::CoreEvent::ReviewProgress {
            review_id,
            stage,
            status,
            model,
            completed,
            total,
        } => console_line!(
            "review.progress {review_id}: {stage} {status} {}/{} {}",
            completed,
            total,
            model.as_deref().unwrap_or("")
        ),
        evohime_core::CoreEvent::RevisionProgress {
            revision_id,
            status,
            model,
        } => console_line!("revision.progress {revision_id}: {status} {model}"),
        evohime_core::CoreEvent::StorageProgress { operation_id, progress } => console_line!(
            "storage.progress {operation_id}: {:?} {}/{}",
            progress.phase,
            progress.completed,
            progress.total.map_or_else(|| "?".into(), |value| value.to_string())
        ),
        evohime_core::CoreEvent::WorkspaceIndexProgress { workspace_path, progress } => console_line!(
            "workspace.index_progress {workspace_path}: {} {}/{} chunks",
            progress.phase,
            progress.indexed_files,
            progress.chunks
        ),
        evohime_core::CoreEvent::WorkspaceRetrievalProgress { workspace_path, progress } => console_line!(
            "workspace.retrieval_progress {workspace_path}: {} iteration={} results={}",
            progress.event_type,
            progress.iteration,
            progress.result_count
        ),
        evohime_core::CoreEvent::ChildWorkflowProjection { projection, .. } => console_line!(
            "child.workflow {}: {:?} rev={} lease={} dead_letter={}",
            projection.child_task_id,
            projection.state,
            projection.revision,
            projection.lease_live,
            projection.dead_letter
        ),
        evohime_core::CoreEvent::WorkflowProgress { run_id, projection } => console_line!(
            "workflow.progress {run_id}: {} node={} attempt={} error={}",
            projection.event_type, projection.node_id, projection.attempt, projection.error_code
        ),
        evohime_core::CoreEvent::WorkspaceBootstrapManifest { workspace_id, operation, status, .. } => console_line!(
            "workspace_bootstrap_manifest.result {workspace_id}: {operation} {status}"
        ),
        evohime_core::CoreEvent::TeamCoordinationPolicies { team_id, operation, status, .. } => console_line!(
            "team_coordination_policies.result {team_id}: {operation} {status}"
        ),
        evohime_core::CoreEvent::MemoryViewsAndAdaptiveRecall { view_id, operation, .. } => console_line!(
            "memory_views_and_adaptive_recall.result {view_id}: {operation}"
        ),
        evohime_core::CoreEvent::ModelEditProtocolRegistry { protocol_id, operation, .. } => console_line!(
            "model_edit_protocol_registry.result {protocol_id}: {operation}"
        ),
        evohime_core::CoreEvent::RemoteConversationChannels { connection_id, operation, .. } => console_line!(
            "remote_conversation_channels.result {connection_id}: {operation}"
        ),
        evohime_core::CoreEvent::PromptCachePlanner { plan_id, operation, .. } => console_line!(
            "prompt_cache_planner.result {plan_id}: {operation}"
        ),
        evohime_core::CoreEvent::DeclarativeRuntimeComponents { component_id, operation, version, .. } => console_line!(
            "declarative_runtime_components.result {component_id}: {operation} version={version}"
        ),
        evohime_core::CoreEvent::GuidedCalibrationSessions { session_id, operation, version, .. } => console_line!(
            "guided_calibration_sessions.result {session_id}: {operation} version={version}"
        ),
        evohime_core::CoreEvent::ExtensionConformanceKit { subject_id, operation, version, .. } => console_line!(
            "extension_conformance_kit.result {subject_id}: {operation} version={version}"
        ),
        evohime_core::CoreEvent::TypedAgentHandoffContract { handoff_id, operation, state, .. } => console_line!(
            "typed_agent_handoff_contract.result {handoff_id}: {operation} {state}"
        ),
        evohime_core::CoreEvent::SchemaDrivenAgentConfiguration { scope, operation, revision, .. } => console_line!(
            "schema_driven_agent_configuration.result {scope}: {operation} revision={revision}"
        ),
        evohime_core::CoreEvent::ExperienceReplayLibrary { scope, operation, revision, .. } => console_line!(
            "experience_replay_library.result {scope}: {operation} revision={revision}"
        ),
        evohime_core::CoreEvent::RuntimeInterventionPipeline { run_id, operation, .. } => console_line!(
            "runtime_intervention_pipeline.result {run_id}: {operation}"
        ),
        evohime_core::CoreEvent::CodeDiagnosticsFeedbackLoop { workspace_root_id, operation, revision, .. } => console_line!(
            "code_diagnostics_feedback_loop.result {workspace_root_id}: {operation} revision={revision}"
        ),
        evohime_core::CoreEvent::CodeReviewLane { review_id, operation, revision, .. } => console_line!(
            "code_review_lane.result {review_id}: {operation} revision={revision}"
        ),
        evohime_core::CoreEvent::StaticAnalysisPacks { pack_id, operation, revision, .. } => console_line!(
            "static_analysis_packs.result {pack_id}: {operation} revision={revision}"
        ),
        evohime_core::CoreEvent::ContextLoadouts { profile_id, operation, revision, .. } => console_line!(
            "context_loadouts.result {profile_id}: {operation} revision={revision}"
        ),
        evohime_core::CoreEvent::SkillSourceLifecycle { installation_id, operation, revision, .. } => console_line!(
            "skill_source_lifecycle.result {installation_id}: {operation} revision={revision}"
        ),
        evohime_core::CoreEvent::KernelCapabilityFacade { record_id, operation, revision, .. } => console_line!(
            "kernel_capability_facade.result {record_id}: {operation} revision={revision}"
        ),
        evohime_core::CoreEvent::AuthorizedSecurityAssessment { assessment_id, operation, revision, .. } => console_line!(
            "authorized_security_assessment.result {assessment_id}: {operation} revision={revision}"
        ),
        evohime_core::CoreEvent::RuntimeServiceGraph { graph_id, operation, revision, .. } => console_line!(
            "runtime_service_graph.result {graph_id}: {operation} revision={revision}"
        ),
        evohime_core::CoreEvent::AgentProgramOptimizer { program_id, operation, revision, .. } => console_line!(
            "agent_program_optimizer.result {program_id}: {operation} revision={revision}"
        ),
        evohime_core::CoreEvent::ProjectKnowledgeNotebook { notebook_id, operation, revision, .. } => console_line!(
            "project_knowledge_notebook.result {notebook_id}: {operation} revision={revision}"
        ),
        evohime_core::CoreEvent::GitRemotePublicationProtocol { protocol_id, operation, revision, .. } => console_line!(
            "git_remote_publication_protocol.result {protocol_id}: {operation} revision={revision}"
        ),
        evohime_core::CoreEvent::VoiceInputDictation { profile_id, operation, revision, .. } => console_line!(
            "voice_input_dictation.result {profile_id}: {operation} revision={revision}"
        ),
        evohime_core::CoreEvent::OfflineExperienceConsolidation { cycle_id, operation, revision, .. } => console_line!(
            "offline_experience_consolidation.result {cycle_id}: {operation} revision={revision}"
        ),
        evohime_core::CoreEvent::DeterministicReviewExecutionPlan { plan_id, operation, revision, .. } => console_line!(
            "deterministic_review_execution_plan.result {plan_id}: {operation} revision={revision}"
        ),
        evohime_core::CoreEvent::WorkflowOptimizationLab { run_id, operation, revision, .. } => console_line!(
            "workflow_optimization_lab.result {run_id}: {operation} revision={revision}"
        ),
        evohime_core::CoreEvent::CoreTopicSubscriptionEventBus { operation, .. } => console_line!(
            "core_topic_subscription_event_bus.result: {operation}"
        ),
        evohime_core::CoreEvent::DependencyAwareTaskGraph { graph_id, operation, revision, .. } => console_line!(
            "dependency_aware_task_graph.result {graph_id}: {operation} revision={revision}"
        ),
        evohime_core::CoreEvent::DeclarativeAgentComponentRegistry { registry_id, operation, revision, .. } => console_line!(
            "declarative_agent_component_registry.result {registry_id}: {operation} revision={revision}"
        ),
        evohime_core::CoreEvent::TypedContextReferences { ref_id, operation, .. } => console_line!(
            "typed_context_references.result {ref_id}: {operation}"
        ),
        evohime_core::CoreEvent::SafeUiExtensionFramework { extension_id, operation, revision, .. } => console_line!(
            "safe_ui_extension_framework.result {extension_id}: {operation} revision={revision}"
        ),
        evohime_core::CoreEvent::CapabilityWorkbench { instance_id, operation, revision, .. } => console_line!(
            "capability_workbench.result {instance_id}: {operation} revision={revision}"
        ),
        evohime_core::CoreEvent::TeamCoordinator { work_item_id, operation, revision, .. } => console_line!(
            "team_coordinator.result {work_item_id}: {operation} revision={revision}"
        ),
    evohime_core::CoreEvent::ProjectInstructionStack { workspace_root, operation, revision, .. } => console_line!(
            "project_instruction_stack.result {workspace_root}: {operation} revision={revision}"
        ),
    evohime_core::CoreEvent::WorkspaceSets { set_id, operation, version, .. } => console_line!(
            "workspace_sets.result {set_id}: {operation} version={version}"
        ),
    evohime_core::CoreEvent::KnowledgeSourceRegistryProjectRole { source_id, operation, version, .. } => console_line!(
            "knowledge_source_registry.result {source_id}: {operation} version={version}"
        ),
        evohime_core::CoreEvent::DurableRemoteTaskBridge { remote_task_id, operation, version, .. } => console_line!(
            "durable_remote_task_bridge.result {remote_task_id}: {operation} version={version}"
        ),
        evohime_core::CoreEvent::MessageInterventionPolicies { operation, version, .. } => console_line!(
            "message_intervention_policies.result: {operation} version={version}"
        ),
        evohime_core::CoreEvent::BatchInvocationRuntime { batch_id, operation, version, .. } => console_line!(
            "batch_invocation_runtime.result {batch_id}: {operation} version={version}"
        ),
        evohime_core::CoreEvent::PolicyAwareToolResultCache { cache_key, operation, version, .. } => console_line!(
            "policy_aware_tool_result_cache.result {cache_key}: {operation} version={version}"
        ),
        evohime_core::CoreEvent::CodeAnchoredIntentMarkers { operation, version, .. } => console_line!(
            "code_anchored_intent_markers.result: {operation} version={version}"
        ),
        evohime_core::CoreEvent::ModelPurposeRouting { operation, version, .. } => console_line!(
            "model_purpose_routing.result: {operation} version={version}"
        ),
        evohime_core::CoreEvent::LocalModelRuntimeManager { operation, version, .. } => console_line!(
            "local_model_runtime_manager.result: {operation} version={version}"
        ),
        evohime_core::CoreEvent::ArchitectureSnapshot { snapshot_id, operation, version, .. } => console_line!(
            "architecture_snapshot.result {snapshot_id}: {operation} version={version}"
        ),
        evohime_core::CoreEvent::AgentGitChangeSets { change_set_id, operation, version, .. } => console_line!(
            "agent_git_change_sets.result {change_set_id}: {operation} version={version}"
        ),
        evohime_core::CoreEvent::ArchitectEditorModelPipeline { pipeline_id, operation, version, .. } => console_line!(
            "architect_editor_pipeline.result {pipeline_id}: {operation} version={version}"
        ),
        evohime_core::CoreEvent::EventVisualizerRegistry { visualizer_id, operation, version, .. } => console_line!("event_visualizer_registry.result {visualizer_id}: {operation} version={version}"),
        evohime_core::CoreEvent::ReasoningOperatorLibrary { operator_id, operation, version, .. } => console_line!("reasoning_operator_library.result {operator_id}: {operation} version={version}"),
        evohime_core::CoreEvent::OutputGuardrailPipeline { pipeline_id, operation, version, .. } => console_line!("output_guardrail_pipeline.result {pipeline_id}: {operation} version={version}"),
        evohime_core::CoreEvent::CustomizationInventory { item_id, operation, version, .. } => console_line!("customization_inventory.result {item_id}: {operation} version={version}"),
        evohime_core::CoreEvent::StandingApprovalProfiles { profile_id, operation, version, .. } => console_line!("standing_approval_profiles.result {profile_id}: {operation} version={version}"),
        evohime_core::CoreEvent::ApprovalPolicyProfiles { profile_id, operation, version, .. } => console_line!("approval_policy_profiles.result {profile_id}: {operation} version={version}"),
        evohime_core::CoreEvent::CheckpointForking { fork_run_id, operation, version, .. } => console_line!("checkpoint_forking.result {fork_run_id}: {operation} version={version}"),
        evohime_core::CoreEvent::PrivacyTelemetryGovernance { category, operation, version, .. } => console_line!("privacy_telemetry_governance.result {category}: {operation} version={version}"),
        evohime_core::CoreEvent::ConversationBridgeAdapters { bridge_id, operation, revision, .. } => console_line!("conversation_bridge_adapters.result {bridge_id}: {operation} revision={revision}"),
        evohime_core::CoreEvent::PersistentAgentOrganizationRegistry { agent_id, operation, revision, .. } => console_line!("persistent_agent_organization_registry.result {agent_id}: {operation} revision={revision}"),
        evohime_core::CoreEvent::ExecutionEnvironmentProfile { profile_id, operation, revision, .. } => console_line!("execution_environment_profile.result {profile_id}: {operation} revision={revision}"),
        evohime_core::CoreEvent::ContextNamespace { operation, revision, .. } => console_line!("context_namespace.result {operation} revision={revision}"),
        evohime_core::CoreEvent::DurableBackgroundExecution { run_id, operation, revision, .. } => console_line!("background_execution.result {run_id}: {operation} revision={revision}"),
        evohime_core::CoreEvent::LanguageIntelligence { request_id, operation, revision, .. } => console_line!("language_intelligence.result {request_id}: {operation} revision={revision}"),
        evohime_core::CoreEvent::MultiReviewerEnsemble { ensemble_id, operation, revision, .. } => console_line!("multi_reviewer_ensemble.result {ensemble_id}: {operation} revision={revision}"),
        evohime_core::CoreEvent::ReviewHistoryCleared { marker_id } => {
            console_line!("review.history_cleared {marker_id}")
        }
    }
}

#[cfg(target_os = "linux")]
fn prepare_linux_data_directory(path: &std::path::Path) -> std::io::Result<()> {
    use std::os::unix::fs::PermissionsExt;

    std::fs::create_dir_all(path)?;
    let metadata = std::fs::symlink_metadata(path)?;
    if !metadata.file_type().is_dir() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::PermissionDenied,
            "Linux Core data path must be a real directory",
        ));
    }
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700))
}

#[cfg(not(any(windows, target_os = "linux")))]
fn main() {
    console_line!("evohime-core {}", evohime_core::CoreVersion::current());
}

/// Resolves the launch context that binds this Core generation to one pipe,
/// one session secret and one Windows identity.
///
/// The supervisor passes a protected context file through
/// `EVOHIME_LAUNCH_CONTEXT`. Without it Core only keeps serving the legacy
/// pipe when the explicit developer flag is enabled.
#[cfg(windows)]
fn launch_context() -> Result<evohime_desktop_ipc::session::LaunchContext, std::io::Error> {
    use evohime_desktop_ipc::session::{
        read_launch_context, validate_pipe_name, LaunchContext, SessionSecret,
    };

    if let Some(path) = std::env::var_os("EVOHIME_LAUNCH_CONTEXT") {
        return read_launch_context(std::path::Path::new(&path));
    }

    if !developer_mode_enabled(std::env::var_os("EVOHIME_DEV_MODE").as_deref()) {
        return Err(std::io::Error::other(
            "EVOHIME_LAUNCH_CONTEXT is required outside explicit developer mode",
        ));
    }

    let pipe_name = match std::env::var("EVOHIME_CORE_PIPE") {
        Ok(pipe) => pipe,
        Err(error) => {
            tracing::debug!(%error, "core pipe environment is unset; using default pipe");
            r"\\.\pipe\evohime-core-v1".into()
        }
    };
    validate_pipe_name(&pipe_name).map_err(|error| std::io::Error::other(error.to_string()))?;
    Ok(LaunchContext {
        pipe_name,
        secret: SessionSecret::generate()
            .map_err(|error| std::io::Error::other(error.to_string()))?,
        expected_user_sid: String::new(),
        expected_logon_session: String::new(),
        issued_at_ms: 0,
        supervisor_pid: 0,
        supervisor_liveness_event: String::new(),
        supervisor_pipe_name: None,
        supervisor_secret: None,
    })
}

#[cfg(windows)]
fn developer_mode_enabled(value: Option<&std::ffi::OsStr>) -> bool {
    value.is_some_and(|value| value == "1")
}

#[cfg(all(test, windows))]
mod tests {
    use super::developer_mode_enabled;
    use std::ffi::OsStr;

    #[test]
    fn developer_mode_requires_explicit_one() {
        assert!(!developer_mode_enabled(None));
        assert!(!developer_mode_enabled(Some(OsStr::new("0"))));
        assert!(!developer_mode_enabled(Some(OsStr::new("true"))));
        assert!(!developer_mode_enabled(Some(OsStr::new("1 "))));
        assert!(developer_mode_enabled(Some(OsStr::new("1"))));
    }
}
