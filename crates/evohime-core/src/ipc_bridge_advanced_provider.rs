use super::*;

impl IpcBridge {
    pub(crate) async fn dispatch_integration_provider_sdk(
        &self,
        request: generated::IntegrationProviderSdkCommand,
    ) -> serde_json::Value {
        let operation = request.operation.as_str();
        if request.schema_version != 1
            || request.request_id.is_empty()
            || request.request_id.len() > 128
            || request.owner_scope != "settings"
            || request.payload.len() > 8 * 1024
        {
            return integration_provider_result(
                &request,
                "rejected",
                "invalid_request",
                serde_json::Value::Null,
            );
        }
        if operation.starts_with("mcp_") {
            return self.dispatch_mcp_connection_operation(&request).await;
        }
        if operation == "list_catalog" || operation == "get_provider" {
            let manifest = match crate::github_public_repository::manifest() {
                Ok(manifest) => manifest,
                Err(_) => {
                    return integration_provider_result(
                        &request,
                        "error",
                        "manifest_unavailable",
                        serde_json::Value::Null,
                    );
                }
            };
            let fixture = match crate::integration_provider_sdk::fixture_echo_manifest() {
                Ok(manifest) => manifest,
                Err(_) => {
                    return integration_provider_result(
                        &request,
                        "error",
                        "fixture_unavailable",
                        serde_json::Value::Null,
                    );
                }
            };
            return integration_provider_result(
                &request,
                "ok",
                "",
                serde_json::json!({"providers":[manifest, fixture]}),
            );
        }
        if operation == "invoke_fixture" {
            let input = match serde_json::from_slice(&request.payload) {
                Ok(value) => value,
                Err(_) => serde_json::Value::Null,
            };
            let result =
                crate::integration_provider_runtime::invoke_fixture("fixture.echo", "echo", input);
            return integration_provider_result(
                &request,
                "ok",
                "",
                serde_json::json!({"result":result}),
            );
        }

        match operation {
            "list_repositories" => {
                let database = self.journal.database().lock().await;
                match evohime_local_storage::github_repository_store::list(database.connection()) {
                    Ok(repositories) => {
                        let repositories: Vec<_> = repositories
                            .into_iter()
                            .map(|repository| {
                                serde_json::json!({
                                    "owner": repository.owner,
                                    "repo": repository.repo,
                                    "created_at_ms": repository.created_at_ms,
                                })
                            })
                            .collect();
                        integration_provider_result(
                            &request,
                            "ok",
                            "",
                            serde_json::json!({"repositories":repositories}),
                        )
                    }
                    Err(_) => integration_provider_result(
                        &request,
                        "error",
                        "storage_error",
                        serde_json::Value::Null,
                    ),
                }
            }
            "add_repository" | "remove_repository" | "refresh_repository" => {
                let input: serde_json::Value = match serde_json::from_slice(&request.payload) {
                    Ok(value) => value,
                    Err(_) => {
                        return integration_provider_result(
                            &request,
                            "rejected",
                            "invalid_payload",
                            serde_json::Value::Null,
                        );
                    }
                };
                let owner = input.get("owner").and_then(serde_json::Value::as_str);
                let repo = input.get("repo").and_then(serde_json::Value::as_str);
                let (Some(owner), Some(repo)) = (owner, repo) else {
                    return integration_provider_result(
                        &request,
                        "rejected",
                        "repository_required",
                        serde_json::Value::Null,
                    );
                };
                let repository = match crate::github_public_repository::RepositoryId::parse(
                    owner.to_owned(),
                    repo.to_owned(),
                ) {
                    Ok(repository) => repository,
                    Err(_) => {
                        return integration_provider_result(
                            &request,
                            "rejected",
                            "invalid_repository",
                            serde_json::Value::Null,
                        );
                    }
                };
                match operation {
                    "add_repository" => {
                        let database = self.journal.database().lock().await;
                        let now_ms = match std::time::SystemTime::now()
                            .duration_since(std::time::UNIX_EPOCH)
                        {
                            Ok(duration) => duration.as_millis().min(i64::MAX as u128) as i64,
                            Err(_) => 0,
                        };
                        match evohime_local_storage::github_repository_store::save(
                            database.connection(),
                            &repository.owner,
                            &repository.repo,
                            now_ms,
                        ) {
                            Ok(inserted) => integration_provider_result(
                                &request,
                                "ok",
                                "",
                                serde_json::json!({"added":inserted}),
                            ),
                            Err(rusqlite::Error::InvalidParameterName(name))
                                if name == "github_repository_limit" =>
                            {
                                integration_provider_result(
                                    &request,
                                    "rejected",
                                    "repository_limit",
                                    serde_json::Value::Null,
                                )
                            }
                            Err(_) => integration_provider_result(
                                &request,
                                "error",
                                "storage_error",
                                serde_json::Value::Null,
                            ),
                        }
                    }
                    "remove_repository" => {
                        let database = self.journal.database().lock().await;
                        match evohime_local_storage::github_repository_store::remove(
                            database.connection(),
                            &repository.owner,
                            &repository.repo,
                        ) {
                            Ok(removed) => integration_provider_result(
                                &request,
                                "ok",
                                "",
                                serde_json::json!({"removed":removed}),
                            ),
                            Err(_) => integration_provider_result(
                                &request,
                                "error",
                                "storage_error",
                                serde_json::Value::Null,
                            ),
                        }
                    }
                    "refresh_repository" => {
                        let is_saved = {
                            let database = self.journal.database().lock().await;
                            match evohime_local_storage::github_repository_store::list(
                                database.connection(),
                            ) {
                                Ok(saved) => saved.iter().any(|entry| {
                                    entry.owner.eq_ignore_ascii_case(&repository.owner)
                                        && entry.repo.eq_ignore_ascii_case(&repository.repo)
                                }),
                                Err(_) => {
                                    return integration_provider_result(
                                        &request,
                                        "error",
                                        "storage_error",
                                        serde_json::Value::Null,
                                    );
                                }
                            }
                        };
                        if !is_saved {
                            return integration_provider_result(
                                &request,
                                "rejected",
                                "repository_not_saved",
                                serde_json::Value::Null,
                            );
                        }
                        match crate::github_public_repository::GitHubPublicRepositoryClient::new() {
                            Err(error) => integration_provider_result(
                                &request,
                                "unavailable",
                                fetch_error_code(error),
                                serde_json::Value::Null,
                            ),
                            Ok(client) => match client.fetch(&repository).await {
                                Ok(projection) => integration_provider_result(
                                    &request,
                                    "ok",
                                    "",
                                    serde_json::json!({"repository":projection}),
                                ),
                                Err(error) => integration_provider_result(
                                    &request,
                                    "unavailable",
                                    fetch_error_code(error),
                                    serde_json::Value::Null,
                                ),
                            },
                        }
                    }
                    _ => integration_provider_result(
                        &request,
                        "unavailable",
                        "unsupported_operation",
                        serde_json::Value::Null,
                    ),
                }
            }
            _ => integration_provider_result(
                &request,
                "unavailable",
                "unsupported_operation",
                serde_json::Value::Null,
            ),
        }
    }

    async fn dispatch_mcp_connection_operation(
        &self,
        request: &generated::IntegrationProviderSdkCommand,
    ) -> serde_json::Value {
        let operation = request.operation.as_str();
        let input = if request.payload.is_empty() {
            serde_json::Value::Null
        } else {
            match serde_json::from_slice::<serde_json::Value>(&request.payload) {
                Ok(value) => value,
                Err(_) => {
                    return integration_provider_result(
                        request,
                        "rejected",
                        "invalid_payload",
                        serde_json::Value::Null,
                    );
                }
            }
        };
        let text = |key: &str| input.get(key).and_then(serde_json::Value::as_str);
        match operation {
            "mcp_list_servers" => {
                let database = self.journal.database().lock().await;
                match evohime_local_storage::mcp_server_store::list_servers(database.connection()) {
                    Ok(servers) => integration_provider_result(
                        request,
                        "ok",
                        "",
                        serde_json::json!({"servers":servers}),
                    ),
                    Err(_) => integration_provider_result(
                        request,
                        "error",
                        "storage_error",
                        serde_json::Value::Null,
                    ),
                }
            }
            "mcp_add_server" => {
                let (Some(display_name), Some(endpoint)) = (text("display_name"), text("endpoint"))
                else {
                    return integration_provider_result(
                        request,
                        "rejected",
                        "server_fields_required",
                        serde_json::Value::Null,
                    );
                };
                let endpoint = match evohime_tool_runtime::mcp::validate_endpoint(endpoint) {
                    Ok(endpoint) => endpoint,
                    Err(_) => {
                        return integration_provider_result(
                            request,
                            "rejected",
                            "invalid_or_unsafe_endpoint",
                            serde_json::Value::Null,
                        );
                    }
                };
                let server_id = format!("mcp.{}", uuid::Uuid::new_v4().simple());
                let server = evohime_local_storage::mcp_server_store::McpServerRecord {
                    server_id: server_id.clone(),
                    display_name: display_name.trim().to_string(),
                    endpoint: endpoint.to_string(),
                    enabled: false,
                    refreshed_at_ms: None,
                };
                let database = self.journal.database().lock().await;
                match evohime_local_storage::mcp_server_store::save_server(
                    database.connection(),
                    &server,
                ) {
                    Ok(()) => integration_provider_result(
                        request,
                        "ok",
                        "",
                        serde_json::json!({"server_id":server_id,"enabled":false}),
                    ),
                    Err(rusqlite::Error::InvalidParameterName(name))
                        if name == "mcp_server_limit" =>
                    {
                        integration_provider_result(
                            request,
                            "rejected",
                            "server_limit",
                            serde_json::Value::Null,
                        )
                    }
                    Err(_) => integration_provider_result(
                        request,
                        "error",
                        "storage_error",
                        serde_json::Value::Null,
                    ),
                }
            }
            "mcp_refresh_server" => {
                let Some(server_id) = text("server_id") else {
                    return integration_provider_result(
                        request,
                        "rejected",
                        "server_id_required",
                        serde_json::Value::Null,
                    );
                };
                let server = {
                    let database = self.journal.database().lock().await;
                    match evohime_local_storage::mcp_server_store::list_servers(
                        database.connection(),
                    ) {
                        Ok(servers) => servers
                            .into_iter()
                            .find(|server| server.server_id == server_id),
                        Err(_) => {
                            return integration_provider_result(
                                request,
                                "error",
                                "storage_error",
                                serde_json::Value::Null,
                            );
                        }
                    }
                };
                let Some(server) = server else {
                    return integration_provider_result(
                        request,
                        "rejected",
                        "server_not_found",
                        serde_json::Value::Null,
                    );
                };
                let discovered = match evohime_tool_runtime::mcp::list_remote_tools(
                    &server.endpoint,
                )
                .await
                {
                    Ok(tools) => tools,
                    Err(error) => {
                        tracing::warn!(server_id = %server.server_id, error = %error, "MCP catalog refresh failed");
                        return integration_provider_result(
                            request,
                            "error",
                            "mcp_unavailable",
                            serde_json::Value::Null,
                        );
                    }
                };
                let stored = discovered
                    .into_iter()
                    .map(|tool| {
                        let input_schema_json = serde_json::to_string(&tool.input_schema)
                            .unwrap_or_else(|_| "{}".into());
                        evohime_local_storage::mcp_server_store::McpToolRecord {
                            server_id: server.server_id.clone(),
                            tool_name: tool.tool_name,
                            title: tool.title,
                            description: tool.description,
                            input_schema_json,
                            enabled: false,
                        }
                    })
                    .collect::<Vec<_>>();
                let now_ms = crate::now_unix_millis().min(i64::MAX as u64) as i64;
                let result = {
                    let database = self.journal.database().lock().await;
                    evohime_local_storage::mcp_server_store::replace_tools(
                        database.connection(),
                        &server.server_id,
                        &stored,
                        now_ms,
                    )
                };
                if result.is_err() {
                    return integration_provider_result(
                        request,
                        "error",
                        "storage_error",
                        serde_json::Value::Null,
                    );
                }
                if let Err(code) = self.sync_mcp_runtime(&server.server_id).await {
                    return integration_provider_result(
                        request,
                        "error",
                        code,
                        serde_json::Value::Null,
                    );
                }
                integration_provider_result(
                    request,
                    "ok",
                    "",
                    serde_json::json!({"server_id":server.server_id,"tools":stored}),
                )
            }
            "mcp_list_tools" => {
                let Some(server_id) = text("server_id") else {
                    return integration_provider_result(
                        request,
                        "rejected",
                        "server_id_required",
                        serde_json::Value::Null,
                    );
                };
                let database = self.journal.database().lock().await;
                match evohime_local_storage::mcp_server_store::list_tools(
                    database.connection(),
                    server_id,
                ) {
                    Ok(tools) => integration_provider_result(
                        request,
                        "ok",
                        "",
                        serde_json::json!({"tools":tools}),
                    ),
                    Err(_) => integration_provider_result(
                        request,
                        "error",
                        "storage_error",
                        serde_json::Value::Null,
                    ),
                }
            }
            "mcp_set_server_enabled" => {
                let (Some(server_id), Some(enabled)) = (
                    text("server_id"),
                    input.get("enabled").and_then(serde_json::Value::as_bool),
                ) else {
                    return integration_provider_result(
                        request,
                        "rejected",
                        "server_fields_required",
                        serde_json::Value::Null,
                    );
                };
                let changed = {
                    let database = self.journal.database().lock().await;
                    evohime_local_storage::mcp_server_store::set_server_enabled(
                        database.connection(),
                        server_id,
                        enabled,
                    )
                };
                match changed {
                    Ok(false) => integration_provider_result(
                        request,
                        "rejected",
                        "server_not_found",
                        serde_json::Value::Null,
                    ),
                    Err(_) => integration_provider_result(
                        request,
                        "error",
                        "storage_error",
                        serde_json::Value::Null,
                    ),
                    Ok(true) => match self.sync_mcp_runtime(server_id).await {
                        Ok(()) => integration_provider_result(
                            request,
                            "ok",
                            "",
                            serde_json::json!({"server_id":server_id,"enabled":enabled}),
                        ),
                        Err(code) => integration_provider_result(
                            request,
                            "error",
                            code,
                            serde_json::Value::Null,
                        ),
                    },
                }
            }
            "mcp_set_tool_enabled" => {
                let (Some(server_id), Some(tool_name), Some(enabled)) = (
                    text("server_id"),
                    text("tool_name"),
                    input.get("enabled").and_then(serde_json::Value::as_bool),
                ) else {
                    return integration_provider_result(
                        request,
                        "rejected",
                        "tool_fields_required",
                        serde_json::Value::Null,
                    );
                };
                let changed = {
                    let database = self.journal.database().lock().await;
                    evohime_local_storage::mcp_server_store::set_tool_enabled(
                        database.connection(),
                        server_id,
                        tool_name,
                        enabled,
                    )
                };
                match changed {
                    Ok(false) => integration_provider_result(
                        request,
                        "rejected",
                        "tool_not_found",
                        serde_json::Value::Null,
                    ),
                    Err(_) => integration_provider_result(
                        request,
                        "error",
                        "storage_error",
                        serde_json::Value::Null,
                    ),
                    Ok(true) => match self.sync_mcp_runtime(server_id).await {
                        Ok(()) => integration_provider_result(
                            request,
                            "ok",
                            "",
                            serde_json::json!({"server_id":server_id,"tool_name":tool_name,"enabled":enabled}),
                        ),
                        Err(code) => integration_provider_result(
                            request,
                            "error",
                            code,
                            serde_json::Value::Null,
                        ),
                    },
                }
            }
            "mcp_remove_server" => {
                let Some(server_id) = text("server_id") else {
                    return integration_provider_result(
                        request,
                        "rejected",
                        "server_id_required",
                        serde_json::Value::Null,
                    );
                };
                let removed = {
                    let database = self.journal.database().lock().await;
                    evohime_local_storage::mcp_server_store::remove_server(
                        database.connection(),
                        server_id,
                    )
                };
                match removed {
                    Ok(true) => {
                        if let Some(tools) = self.tools.as_ref() {
                            if tools.mcp_servers().remove(server_id).is_err() {
                                return integration_provider_result(
                                    request,
                                    "error",
                                    "registry_unavailable",
                                    serde_json::Value::Null,
                                );
                            }
                        }
                        integration_provider_result(
                            request,
                            "ok",
                            "",
                            serde_json::json!({"removed":true}),
                        )
                    }
                    Ok(false) => integration_provider_result(
                        request,
                        "rejected",
                        "server_not_found",
                        serde_json::Value::Null,
                    ),
                    Err(_) => integration_provider_result(
                        request,
                        "error",
                        "storage_error",
                        serde_json::Value::Null,
                    ),
                }
            }
            _ => integration_provider_result(
                request,
                "unavailable",
                "unsupported_operation",
                serde_json::Value::Null,
            ),
        }
    }

    async fn sync_mcp_runtime(&self, server_id: &str) -> Result<(), &'static str> {
        let runtime = self
            .tools
            .as_ref()
            .ok_or("tool_registry_unavailable")?
            .mcp_servers();
        let database = self.journal.database().lock().await;
        let server = evohime_local_storage::mcp_server_store::list_servers(database.connection())
            .map_err(|_| "storage_error")?
            .into_iter()
            .find(|server| server.server_id == server_id)
            .ok_or("server_not_found")?;
        let tools =
            evohime_local_storage::mcp_server_store::list_tools(database.connection(), server_id)
                .map_err(|_| "storage_error")?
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
        runtime
            .replace(
                evohime_tool_runtime::mcp_server_registry::McpServerDefinition {
                    server_id: server.server_id,
                    display_name: server.display_name,
                    endpoint: server.endpoint,
                    enabled: server.enabled,
                    tools,
                },
            )
            .map_err(|_| "registry_unavailable")?;
        Ok(())
    }

    pub(crate) async fn dispatch_event_trigger_runtime(
        &self,
        request: generated::EventTriggerRuntimeCommand,
    ) -> serde_json::Value {
        let operation = request.operation.as_str();
        if request.schema_version != 1
            || request.request_id.is_empty()
            || request.owner_scope.is_empty()
            || request.owner_scope.len() > 256
            || request.payload.len() > 64 * 1024
        {
            return serde_json::json!({"schema_version":1,"request_id":request.request_id,"operation":operation,"status":"rejected","error_code":"invalid_request"});
        }
        match operation {
            "list" => {
                let database = self.journal.database().lock().await;
                match evohime_local_storage::list_event_trigger_definitions::<
                    crate::event_trigger_runtime::TriggerDefinition,
                >(database.connection(), &request.owner_scope)
                {
                    Ok(triggers) => {
                        let triggers: Vec<_> = triggers
                            .into_iter()
                            .filter(|stored| {
                                stored.definition.state
                                    != crate::event_trigger_runtime::TriggerState::Deleted
                            })
                            .collect();
                        let workflow_templates: Vec<_> = crate::workflow_templates::catalog()
                            .into_iter()
                            .filter_map(|template| {
                                let execution_hash =
                                    crate::event_trigger_runtime::canonical_hash(template.graph())
                                        .ok()?;
                                Some(serde_json::json!({
                                    "template_id": template.template_id,
                                    "version": template.version,
                                    "display_name": template.display_name,
                                    "inputs": template.inputs,
                                    "execution_hash": execution_hash,
                                }))
                            })
                            .collect();
                        serde_json::json!({
                            "schema_version": 1, "request_id": request.request_id, "operation": operation,
                            "status": "ok", "triggers": triggers,
                            "workflow_templates": workflow_templates,
                            "sources": {"local_workspace_event": if cfg!(windows) { "available" } else { "unavailable" }, "system_event": "available", "integration_webhook": "unavailable"},
                            "error_code": ""
                        })
                    }
                    Err(_) => serde_json::json!({
                        "schema_version": 1, "request_id": request.request_id, "operation": operation,
                        "status": "error", "triggers": [], "error_code": "storage_error"
                    }),
                }
            }
            "get" | "pause" | "resume" | "delete" => {
                let payload: serde_json::Value = match serde_json::from_slice(&request.payload) {
                    Ok(value) => value,
                    Err(_) => return event_trigger_runtime_failure(&request, "invalid_payload"),
                };
                let Some(trigger_id) = payload
                    .get("trigger_id")
                    .and_then(serde_json::Value::as_str)
                else {
                    return event_trigger_runtime_failure(&request, "invalid_trigger_id");
                };
                let database = self.journal.database().lock().await;
                let store =
                    evohime_local_storage::get_event_trigger_definition::<
                        crate::event_trigger_runtime::TriggerDefinition,
                    >(database.connection(), trigger_id, &request.owner_scope);
                let definition = match store {
                    Ok(Some(definition)) => definition,
                    Ok(None) => return event_trigger_runtime_failure(&request, "unknown_trigger"),
                    Err(_) => return event_trigger_runtime_failure(&request, "storage_error"),
                };
                match operation {
                    "get" => serde_json::json!({
                        "schema_version": 1, "request_id": request.request_id, "operation": operation,
                        "status": "ok", "trigger": definition, "error_code": ""
                    }),
                    "resume" => {
                        let workspace = std::path::Path::new(&definition.workspace_path);
                        if !matches!(
                            definition.source_kind,
                            crate::event_trigger_runtime::SourceKind::SystemEvent
                                | crate::event_trigger_runtime::SourceKind::LocalWorkspaceEvent
                        ) || !workspace.is_absolute()
                            || !workspace.is_dir()
                            || (definition.source_kind
                                == crate::event_trigger_runtime::SourceKind::LocalWorkspaceEvent
                                && !cfg!(windows))
                        {
                            return event_trigger_runtime_failure(&request, "source_unavailable");
                        }
                        if definition.source_kind
                            == crate::event_trigger_runtime::SourceKind::LocalWorkspaceEvent
                        {
                            let canonical_workspace = match workspace.canonicalize() {
                                Ok(path) => path,
                                Err(_) => {
                                    return event_trigger_runtime_failure(
                                        &request,
                                        "source_unavailable",
                                    );
                                }
                            };
                            let active_roots =
                                match evohime_local_storage::list_event_trigger_definitions::<
                                    crate::event_trigger_runtime::TriggerDefinition,
                                >(
                                    database.connection(), &request.owner_scope
                                ) {
                                    Ok(definitions) => definitions,
                                    Err(_) => {
                                        return event_trigger_runtime_failure(
                                            &request,
                                            "storage_error",
                                        );
                                    }
                                };
                            let active_roots: std::collections::HashSet<_> = active_roots
                                .into_iter()
                                .filter(|stored| {
                                    stored.definition.state == crate::event_trigger_runtime::TriggerState::Active
                                        && stored.definition.source_kind == crate::event_trigger_runtime::SourceKind::LocalWorkspaceEvent
                                })
                                .filter_map(|stored| std::path::Path::new(&stored.definition.workspace_path).canonicalize().ok())
                                .collect();
                            if !active_roots.contains(&canonical_workspace)
                                && active_roots.len() >= 32
                            {
                                return event_trigger_runtime_failure(
                                    &request,
                                    "workspace_watch_root_limit",
                                );
                            }
                        }
                        let current_version =
                            match evohime_local_storage::event_trigger_definition_version(
                                database.connection(),
                                trigger_id,
                                &request.owner_scope,
                            ) {
                                Ok(Some(version)) => version,
                                Ok(None) => {
                                    return event_trigger_runtime_failure(
                                        &request,
                                        "unknown_trigger",
                                    );
                                }
                                Err(_) => {
                                    return event_trigger_runtime_failure(
                                        &request,
                                        "storage_error",
                                    );
                                }
                            };
                        if current_version != request.expected_version {
                            return event_trigger_runtime_failure(&request, "stale_version");
                        }
                        let Some(next_version) = current_version.checked_add(1) else {
                            return event_trigger_runtime_failure(&request, "revision_limit");
                        };
                        let mut definition = definition;
                        definition.state = crate::event_trigger_runtime::TriggerState::Active;
                        definition.content_hash.clear();
                        let Ok(hash) = crate::event_trigger_runtime::canonical_hash(&definition)
                        else {
                            return event_trigger_runtime_failure(&request, "invalid_definition");
                        };
                        definition.content_hash = hash.clone();
                        if evohime_local_storage::put_event_trigger_definition(
                            database.connection(),
                            trigger_id,
                            &request.owner_scope,
                            &definition,
                            &hash,
                            next_version,
                            crate::task_memory::now_millis() as i64,
                        )
                        .is_err()
                        {
                            return event_trigger_runtime_failure(&request, "storage_error");
                        }
                        serde_json::json!({
                            "schema_version": 1, "request_id": request.request_id, "operation": operation,
                            "status": "ok", "trigger": definition, "version": next_version,
                            "error_code": ""
                        })
                    }
                    _ => {
                        let current_version =
                            match evohime_local_storage::event_trigger_definition_version(
                                database.connection(),
                                trigger_id,
                                &request.owner_scope,
                            ) {
                                Ok(Some(version)) => version,
                                Ok(None) => {
                                    return event_trigger_runtime_failure(
                                        &request,
                                        "unknown_trigger",
                                    );
                                }
                                Err(_) => {
                                    return event_trigger_runtime_failure(
                                        &request,
                                        "storage_error",
                                    );
                                }
                            };
                        if current_version != request.expected_version {
                            return event_trigger_runtime_failure(&request, "stale_version");
                        }
                        let mut definition = definition;
                        definition.state = match operation {
                            "pause" => crate::event_trigger_runtime::TriggerState::Paused,
                            "delete" => crate::event_trigger_runtime::TriggerState::Deleted,
                            _ => {
                                return event_trigger_runtime_failure(
                                    &request,
                                    "unsupported_operation",
                                );
                            }
                        };
                        definition.content_hash.clear();
                        let Ok(hash) = crate::event_trigger_runtime::canonical_hash(&definition)
                        else {
                            return event_trigger_runtime_failure(&request, "invalid_definition");
                        };
                        definition.content_hash = hash.clone();
                        let Some(next_version) = current_version.checked_add(1) else {
                            return event_trigger_runtime_failure(&request, "revision_limit");
                        };
                        if evohime_local_storage::put_event_trigger_definition(
                            database.connection(),
                            trigger_id,
                            &request.owner_scope,
                            &definition,
                            &hash,
                            next_version,
                            crate::task_memory::now_millis() as i64,
                        )
                        .is_err()
                        {
                            return event_trigger_runtime_failure(&request, "storage_error");
                        }
                        serde_json::json!({
                            "schema_version": 1, "request_id": request.request_id, "operation": operation,
                            "status": "ok", "trigger": definition, "version": next_version,
                            "error_code": ""
                        })
                    }
                }
            }
            "events" => {
                let payload: serde_json::Value = match serde_json::from_slice(&request.payload) {
                    Ok(value) => value,
                    Err(_) => return event_trigger_runtime_failure(&request, "invalid_payload"),
                };
                let Some(trigger_id) = payload
                    .get("trigger_id")
                    .and_then(serde_json::Value::as_str)
                else {
                    return event_trigger_runtime_failure(&request, "invalid_trigger_id");
                };
                let database = self.journal.database().lock().await;
                match evohime_local_storage::list_event_trigger_events(
                    database.connection(),
                    trigger_id,
                    &request.owner_scope,
                    crate::task_memory::now_millis() as i64,
                    20,
                ) {
                    Ok(events) => serde_json::json!({
                        "schema_version": 1, "request_id": request.request_id, "operation": operation,
                        "status": "ok", "events": events, "error_code": ""
                    }),
                    Err(_) => event_trigger_runtime_failure(&request, "storage_error"),
                }
            }
            "save" => {
                let mut definition: crate::event_trigger_runtime::TriggerDefinition =
                    match serde_json::from_slice(&request.payload) {
                        Ok(value) => value,
                        Err(_) => {
                            return event_trigger_runtime_failure(&request, "invalid_payload");
                        }
                    };
                if definition.owner_scope != request.owner_scope
                    || definition.state == crate::event_trigger_runtime::TriggerState::Active
                    || crate::event_trigger_runtime::validate_definition(&definition).is_err()
                {
                    return event_trigger_runtime_failure(&request, "invalid_definition");
                }
                let Some(template) =
                    crate::workflow_templates::template(&definition.workflow.workflow_id)
                else {
                    return event_trigger_runtime_failure(&request, "workflow_binding_invalid");
                };
                let Ok(execution_hash) =
                    crate::event_trigger_runtime::canonical_hash(template.graph())
                else {
                    return event_trigger_runtime_failure(&request, "workflow_binding_invalid");
                };
                if definition.workflow.workflow_version != u64::from(template.version)
                    || definition.workflow.execution_hash != execution_hash
                    || template.inputs.iter().any(|input| {
                        input.required && !definition.mapping.contains_key(&input.name)
                    })
                    || definition
                        .mapping
                        .keys()
                        .any(|key| !template.inputs.iter().any(|input| input.name == *key))
                {
                    return event_trigger_runtime_failure(&request, "workflow_binding_invalid");
                }
                let database = self.journal.database().lock().await;
                let current = evohime_local_storage::event_trigger_definition_version(
                    database.connection(),
                    &definition.trigger_id,
                    &request.owner_scope,
                );
                let current_version = match current {
                    Ok(Some(version)) => version,
                    Ok(None) => 0,
                    Err(_) => return event_trigger_runtime_failure(&request, "storage_error"),
                };
                if current_version == 0 {
                    match evohime_local_storage::event_trigger_definition_owner_scope(
                        database.connection(),
                        &definition.trigger_id,
                    ) {
                        Ok(Some(_)) => {
                            return event_trigger_runtime_failure(&request, "trigger_id_conflict");
                        }
                        Ok(None) => {}
                        Err(_) => return event_trigger_runtime_failure(&request, "storage_error"),
                    }
                }
                if current_version != request.expected_version {
                    return event_trigger_runtime_failure(&request, "stale_version");
                }
                definition.state = crate::event_trigger_runtime::TriggerState::Draft;
                definition.content_hash.clear();
                let Ok(hash) = crate::event_trigger_runtime::canonical_hash(&definition) else {
                    return event_trigger_runtime_failure(&request, "invalid_definition");
                };
                definition.content_hash = hash.clone();
                let Some(next_version) = current_version.checked_add(1) else {
                    return event_trigger_runtime_failure(&request, "revision_limit");
                };
                if evohime_local_storage::put_event_trigger_definition(
                    database.connection(),
                    &definition.trigger_id,
                    &request.owner_scope,
                    &definition,
                    &hash,
                    next_version,
                    crate::task_memory::now_millis() as i64,
                )
                .is_err()
                {
                    return event_trigger_runtime_failure(&request, "storage_error");
                }
                serde_json::json!({
                    "schema_version": 1, "request_id": request.request_id, "operation": operation,
                    "status": "ok", "trigger": definition, "version": next_version,
                    "error_code": ""
                })
            }
            _ => serde_json::json!({
                "schema_version": 1, "request_id": request.request_id, "operation": operation,
                "status": "unavailable", "error_code": "unsupported_operation"
            }),
        }
    }

    pub(crate) async fn dispatch_invocation_preset(
        &self,
        request: generated::InvocationPresetCommand,
    ) -> serde_json::Value {
        if request.schema_version != 1
            || request.request_id.is_empty()
            || request.owner_scope.is_empty()
        {
            return serde_json::json!({"schema_version":1,"request_id":request.request_id,"operation":request.operation,"status":"rejected","error_code":"invalid_request"});
        }
        if request.operation == "run" {
            let envelope: InvocationPresetRunPayload = match serde_json::from_slice(
                &request.payload,
            ) {
                Ok(value) => value,
                Err(_) => {
                    return serde_json::json!({"schema_version":1,"request_id":request.request_id,"operation":"run","status":"rejected","error_code":"invalid_payload"});
                }
            };
            let preset_id = envelope.preset_id.as_str();
            let revision = envelope.revision;
            let workspace = envelope.workspace_path;
            let idempotency = if request.idempotency_key.is_empty() {
                request.request_id.clone()
            } else {
                request.idempotency_key.clone()
            };
            let mut preset = {
                let database = self.journal.database().lock().await;
                let Some((content, stored_hash, state)) =
                    evohime_local_storage::invocation_presets_store::read_revision(
                        database.connection(),
                        &request.owner_scope,
                        preset_id,
                        revision,
                    )
                    .ok()
                    .flatten()
                else {
                    return serde_json::json!({"schema_version":1,"request_id":request.request_id,"operation":"run","status":"rejected","error_code":"unknown_preset_revision"});
                };
                if state != "ready" {
                    return serde_json::json!({"schema_version":1,"request_id":request.request_id,"operation":"run","status":"blocked","error_code":"needs_rebinding_or_migration"});
                }
                let Ok(preset) =
                    serde_json::from_str::<crate::invocation_presets::InvocationPreset>(&content)
                else {
                    return serde_json::json!({"schema_version":1,"request_id":request.request_id,"operation":"run","status":"rejected","error_code":"corrupt_preset"});
                };
                if preset.content_hash != stored_hash
                    || preset.canonical_content_hash().ok().as_deref() != Some(stored_hash.as_str())
                {
                    return serde_json::json!({"schema_version":1,"request_id":request.request_id,"operation":"run","status":"rejected","error_code":"preset_hash_mismatch"});
                }
                preset
            };
            for (key, value) in envelope.temporary_overrides {
                if preset.input_values.contains_key(&key) {
                    preset.input_values.insert(key, value);
                }
            }
            return match self
                .start_invocation_preset(preset, workspace, idempotency, None)
                .await
            {
                Ok(run_id) => {
                    serde_json::json!({"schema_version":1,"request_id":request.request_id,"operation":"run","status":"started","run_id":run_id,"error_code":""})
                }
                Err(error) => {
                    serde_json::json!({"schema_version":1,"request_id":request.request_id,"operation":"run","status":"blocked","error_code":error})
                }
            };
        }
        let database = self.journal.database().lock().await;
        let connection = database.connection();
        match request.operation.as_str() {
            "list" => {
                let mut statement = match connection.prepare("SELECT id, revision, content_hash, state FROM invocation_presets WHERE owner_scope=?1 ORDER BY id, revision DESC LIMIT ?2") { Ok(statement) => statement, Err(_) => return serde_json::json!({"schema_version":1,"request_id":request.request_id,"status":"error","error_code":"storage_error"}) };
                let limit = if request.expected_revision == 0 {
                    50
                } else {
                    request.expected_revision.min(100)
                };
                let rows = statement.query_map(rusqlite::params![request.owner_scope, limit as i64], |row| Ok(serde_json::json!({"id":row.get::<_,String>(0)?,"revision":row.get::<_,i64>(1)? as u64,"content_hash":row.get::<_,String>(2)?,"state":row.get::<_,String>(3)?}))).and_then(|rows| rows.collect::<Result<Vec<_>, _>>());
                match rows {
                    Ok(presets) => {
                        serde_json::json!({"schema_version":1,"request_id":request.request_id,"operation":"list","status":"ok","presets":presets,"error_code":""})
                    }
                    Err(_) => {
                        serde_json::json!({"schema_version":1,"request_id":request.request_id,"operation":"list","status":"error","presets":[],"error_code":"storage_error"})
                    }
                }
            }
            "create" | "save" => {
                let mut preset: crate::invocation_presets::InvocationPreset =
                    match serde_json::from_slice(&request.payload) {
                        Ok(value) => value,
                        Err(_) => {
                            return serde_json::json!({"schema_version":1,"request_id":request.request_id,"status":"rejected","error_code":"invalid_payload"});
                        }
                    };
                if preset.owner_scope != request.owner_scope {
                    return serde_json::json!({"schema_version":1,"request_id":request.request_id,"status":"rejected","error_code":"owner_scope_mismatch"});
                }
                if let Err(error) = preset.validate() {
                    return serde_json::json!({"schema_version":1,"request_id":request.request_id,"status":"rejected","error_code":error.to_string()});
                }
                preset.content_hash = match preset.canonical_content_hash() {
                    Ok(hash) => hash,
                    Err(_) => {
                        return serde_json::json!({"schema_version":1,"request_id":request.request_id,"status":"rejected","error_code":"preset_serialization_failed"});
                    }
                };
                let content = serde_json::to_string(&preset).unwrap_or_default();
                let state = serde_json::to_value(preset.state)
                    .unwrap_or_default()
                    .as_str()
                    .unwrap_or("ready")
                    .to_string();
                match evohime_local_storage::invocation_presets_store::save_revision(
                    connection,
                    evohime_local_storage::invocation_presets_store::SaveRevisionInput {
                        owner_scope: &preset.owner_scope,
                        id: &preset.id,
                        revision: preset.revision,
                        content_json: &content,
                        content_hash: &preset.content_hash,
                        state: &state,
                        now_ms: crate::task_memory::now_millis() as i64,
                    },
                ) {
                    Ok(true) => {
                        serde_json::json!({"schema_version":1,"request_id":request.request_id,"operation":request.operation,"status":"saved","preset_id":preset.id,"revision":preset.revision,"content_hash":preset.content_hash,"error_code":""})
                    }
                    Ok(false) => {
                        serde_json::json!({"schema_version":1,"request_id":request.request_id,"operation":request.operation,"status":"conflict","preset_id":preset.id,"revision":preset.revision,"error_code":"duplicate_revision"})
                    }
                    Err(_) => {
                        serde_json::json!({"schema_version":1,"request_id":request.request_id,"operation":request.operation,"status":"error","error_code":"storage_error"})
                    }
                }
            }
            "sanitize" => match crate::invocation_presets::sanitize_completed_run(
                &serde_json::from_slice(&request.payload).unwrap_or_default(),
            ) {
                Ok(preview) => {
                    serde_json::json!({"schema_version":1,"request_id":request.request_id,"operation":"sanitize","status":"preview","preview":preview,"error_code":""})
                }
                Err(error) => {
                    serde_json::json!({"schema_version":1,"request_id":request.request_id,"operation":"sanitize","status":"rejected","error_code":error.to_string()})
                }
            },
            "preview_migration" | "migrate" => {
                let envelope: serde_json::Value =
                    serde_json::from_slice(&request.payload).unwrap_or_default();
                let preset_id = envelope
                    .get("preset_id")
                    .and_then(|v| v.as_str())
                    .unwrap_or_default();
                let source_revision = envelope
                    .get("source_revision")
                    .and_then(|v| v.as_u64())
                    .unwrap_or(0);
                let migration: crate::invocation_presets::PresetMigrationRequest =
                    match serde_json::from_value(
                        envelope.get("migration").cloned().unwrap_or_default(),
                    ) {
                        Ok(value) => value,
                        Err(_) => {
                            return serde_json::json!({"schema_version":1,"request_id":request.request_id,"operation":request.operation,"status":"rejected","error_code":"invalid_migration"});
                        }
                    };
                let Some((content, stored_hash, _state)) =
                    evohime_local_storage::invocation_presets_store::read_revision(
                        connection,
                        &request.owner_scope,
                        preset_id,
                        source_revision,
                    )
                    .ok()
                    .flatten()
                else {
                    return serde_json::json!({"schema_version":1,"request_id":request.request_id,"operation":request.operation,"status":"rejected","error_code":"unknown_preset_revision"});
                };
                let source: crate::invocation_presets::InvocationPreset = match serde_json::from_str(
                    &content,
                ) {
                    Ok(value) => value,
                    Err(_) => {
                        return serde_json::json!({"schema_version":1,"request_id":request.request_id,"operation":request.operation,"status":"rejected","error_code":"corrupt_preset"});
                    }
                };
                if source.content_hash != stored_hash
                    || source.canonical_content_hash().ok().as_deref() != Some(stored_hash.as_str())
                    || migration.source_revision != source_revision
                {
                    return serde_json::json!({"schema_version":1,"request_id":request.request_id,"operation":request.operation,"status":"rejected","error_code":"preset_hash_mismatch"});
                }
                if request.operation == "preview_migration" {
                    return match crate::invocation_presets::preview_migration(&source, &migration) {
                        Ok(preview) => {
                            serde_json::json!({"schema_version":1,"request_id":request.request_id,"operation":"preview_migration","status":"preview","preview":preview,"error_code":""})
                        }
                        Err(error) => {
                            serde_json::json!({"schema_version":1,"request_id":request.request_id,"operation":"preview_migration","status":"rejected","error_code":error.to_string()})
                        }
                    };
                }
                let migrated = match crate::invocation_presets::migrate_preset(
                    &source,
                    &migration,
                    crate::task_memory::now_millis() as i64,
                ) {
                    Ok(value) => value,
                    Err(error) => {
                        return serde_json::json!({"schema_version":1,"request_id":request.request_id,"operation":"migrate","status":"rejected","error_code":error.to_string()});
                    }
                };
                let content = serde_json::to_string(&migrated).unwrap_or_default();
                let state = serde_json::to_value(migrated.state)
                    .unwrap_or_default()
                    .as_str()
                    .unwrap_or("ready")
                    .to_string();
                match evohime_local_storage::invocation_presets_store::save_revision(
                    connection,
                    evohime_local_storage::invocation_presets_store::SaveRevisionInput {
                        owner_scope: &migrated.owner_scope,
                        id: &migrated.id,
                        revision: migrated.revision,
                        content_json: &content,
                        content_hash: &migrated.content_hash,
                        state: &state,
                        now_ms: migrated.updated_at_ms,
                    },
                ) {
                    Ok(true) => {
                        serde_json::json!({"schema_version":1,"request_id":request.request_id,"operation":"migrate","status":"migrated","preset_id":migrated.id,"revision":migrated.revision,"content_hash":migrated.content_hash,"error_code":""})
                    }
                    Ok(false) => {
                        serde_json::json!({"schema_version":1,"request_id":request.request_id,"operation":"migrate","status":"conflict","error_code":"duplicate_revision"})
                    }
                    Err(_) => {
                        serde_json::json!({"schema_version":1,"request_id":request.request_id,"operation":"migrate","status":"error","error_code":"storage_error"})
                    }
                }
            }
            _ => {
                serde_json::json!({"schema_version":1,"request_id":request.request_id,"operation":request.operation,"status":"unavailable","error_code":"unsupported_operation"})
            }
        }
    }
}

fn event_trigger_runtime_failure(
    request: &generated::EventTriggerRuntimeCommand,
    error_code: &str,
) -> serde_json::Value {
    serde_json::json!({
        "schema_version": 1,
        "request_id": request.request_id,
        "operation": request.operation,
        "status": "rejected",
        "error_code": error_code,
    })
}

fn integration_provider_result(
    request: &generated::IntegrationProviderSdkCommand,
    status: &str,
    error_code: &str,
    projection: serde_json::Value,
) -> serde_json::Value {
    let mut result = serde_json::json!({
        "schema_version":1,
        "request_id":request.request_id,
        "status":status,
        "operation":request.operation,
        "error_code":error_code,
    });
    if let (Some(target), Some(source)) = (result.as_object_mut(), projection.as_object()) {
        target.extend(
            source
                .iter()
                .map(|(key, value)| (key.clone(), value.clone())),
        );
    }
    result
}

fn fetch_error_code(error: crate::github_public_repository::FetchError) -> &'static str {
    use crate::github_public_repository::FetchError;
    match error {
        FetchError::Busy => "refresh_in_progress",
        FetchError::NotFound => "repository_not_found",
        FetchError::RateLimited => "github_rate_limited",
        FetchError::TimedOut => "github_timeout",
        FetchError::Network => "github_unavailable",
        FetchError::Oversized => "github_response_too_large",
        FetchError::InvalidResponse => "github_invalid_response",
    }
}
