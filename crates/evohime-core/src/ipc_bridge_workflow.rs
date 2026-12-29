use super::*;

impl IpcBridge {
    /// Recovers durable workflow runs before the Core starts accepting IPC.
    ///
    /// The existing workflow store owns interrupted-run semantics; this method
    /// only wires that recovery into the Core process startup path.
    pub async fn recover_workflow_runs_on_startup(
        &self,
    ) -> Result<
        evohime_local_storage::workflow_store::RecoveryOutcome,
        evohime_local_storage::workflow_store::WorkflowStoreError,
    > {
        self.journal
            .recover_workflow_runs(crate::task_memory::now_millis() as i64)
            .await
    }

    // ------------------------------------------------------------------
    // Workflow orchestration (план 06.3).
    //
    // Мост здесь только курьер. Он не планирует граф, не решает порядок и не
    // выполняет узлы: всё это делает `workflow_runtime`, а наружу уходит
    // bounded projection — идентификаторы, состояния и коды. Ни prompt, ни
    // сырой вывод child, ни содержимое контекста через эти команды не
    // проходят.
    // ------------------------------------------------------------------

    /// Собирает runtime под конкретный рабочий каталог.
    ///
    /// Runtime создаётся на команду, а не хранится: состояние запуска durable,
    /// поэтому «живого» объекта между командами не требуется, а рабочий
    /// каталог у каждого запуска свой.
    pub(crate) fn dispatch_list_workflow_templates(&self) -> serde_json::Value {
        let templates: Vec<serde_json::Value> = crate::workflow_templates::catalog()
            .into_iter()
            .map(|template| {
                serde_json::json!({
                    "template_id": template.template_id,
                    "version": template.version,
                    "display_name": template.display_name,
                    "description": template.description,
                    "inputs": template
                        .inputs
                        .iter()
                        .map(|input| serde_json::json!({
                            "name": input.name,
                            "title": input.title,
                            "required": input.required,
                            "max_chars": input.max_chars,
                        }))
                        .collect::<Vec<_>>(),
                    "required_capabilities": template.required_capabilities,
                    "schedule_eligibility": template.schedule_eligibility.as_str(),
                    "preview": template.preview,
                    "node_count": template.graph().nodes.len(),
                })
            })
            .collect();
        serde_json::json!({ "templates": templates, "error_code": "" })
    }

    pub(crate) fn dispatch_workflow_definition(
        &self,
        request: generated::GetWorkflowDefinition,
    ) -> serde_json::Value {
        let Some(template) = crate::workflow_templates::template(&request.template_id) else {
            return serde_json::json!({
                "template_id": request.template_id,
                "nodes": Vec::<serde_json::Value>::new(),
                "edges": Vec::<serde_json::Value>::new(),
                "error_code": "unknown_template",
            });
        };
        let graph = template.graph();
        serde_json::json!({
            "template_id": template.template_id,
            "version": template.version,
            "display_name": template.display_name,
            "graph_id": graph.graph_id,
            "graph_version": graph.version,
            "graph_hash": graph.canonical_hash(),
            "schedule_eligibility": template.schedule_eligibility.as_str(),
            "preview": template.preview,
            "nodes": graph
                .nodes
                .iter()
                .map(|node| serde_json::json!({
                    "node_id": node.id,
                    "action_kind": node.node_type.action_kind(),
                    "approval_required": node.execution.approval.required,
                    "block_id": node
                        .block
                        .as_ref()
                        .map(|block| block.block_id.clone())
                        .unwrap_or_default(),
                    "block_version": node
                        .block
                        .as_ref()
                        .map(|block| block.block_version)
                        .unwrap_or_default(),
                }))
                .collect::<Vec<_>>(),
            "edges": graph
                .edges
                .iter()
                .map(|edge| serde_json::json!({
                    "from_node": edge.from_node,
                    "to_node": edge.to_node,
                    "channel": match edge.channel {
                        crate::workflow::EdgeChannel::Failure => "failure",
                        crate::workflow::EdgeChannel::Data => "data",
                    },
                }))
                .collect::<Vec<_>>(),
            "error_code": "",
        })
    }

    pub(crate) async fn dispatch_start_workflow(
        &self,
        request: generated::StartWorkflow,
    ) -> serde_json::Value {
        let Some(template) = crate::workflow_templates::template(&request.template_id) else {
            return workflow_start_failure("unknown_template");
        };
        let inputs: std::collections::BTreeMap<String, String> = request
            .inputs
            .iter()
            .map(|input| (input.name.clone(), input.value.clone()))
            .collect();
        let graph = match template.instantiate(&inputs) {
            Ok(graph) => graph,
            Err(error) => return workflow_start_failure(error.code()),
        };

        // Идемпотентность: тот же ключ даёт тот же `run_id`, поэтому двойной
        // клик возвращает первый запуск, а не создаёт второй.
        let run_id = if request.idempotency_key.trim().is_empty() {
            uuid::Uuid::new_v4().to_string()
        } else {
            let digest = <sha2::Sha256 as sha2::Digest>::digest(
                format!("{}|{}", request.template_id, request.idempotency_key).as_bytes(),
            );
            format!("wf-{}", hex_encode(&digest[..16]))
        };
        if let Ok(Some(existing)) = self.journal.workflow_run(&run_id).await {
            return serde_json::json!({
                "run_id": existing.run_id,
                "state": existing.state.as_str(),
                "graph_hash": existing.graph_hash,
                "deduplicated": true,
                "error_code": "",
            });
        }

        let workspace_path = request.workspace_path.clone();
        let runtime = self.workflow_runtime(&workspace_path);
        let start = crate::workflow_runtime::StartWorkflowRequest {
            run_id: run_id.clone(),
            task_id: if request.task_id.trim().is_empty() {
                run_id.clone()
            } else {
                request.task_id.clone()
            },
            workspace_path: workspace_path.clone(),
            template_id: template.template_id.clone(),
            template_version: template.version,
            inputs,
            graph,
            parent: workflow_parent_capabilities(),
        };
        match runtime.start(start).await {
            Ok(run_id) => {
                if !self
                    .spawn_workflow_drive(run_id.clone(), workspace_path)
                    .await
                {
                    return workflow_start_failure("background_task_capacity_exhausted");
                }
                serde_json::json!({
                    "run_id": run_id,
                    "state": "pending",
                    "graph_hash": "",
                    "deduplicated": false,
                    "error_code": "",
                })
            }
            Err(error) => workflow_start_failure(error.code()),
        }
    }

    pub(crate) async fn dispatch_workflow_run(
        &self,
        request: generated::GetWorkflowRun,
    ) -> serde_json::Value {
        let workspace = self.journal.workflow_run_workspace(&request.run_id).await;
        let runtime = self.workflow_runtime(&workspace);
        match runtime.projection(&request.run_id).await {
            Ok(Some(projection)) => {
                let mut value = serde_json::to_value(&projection).unwrap_or_default();
                if let Some(object) = value.as_object_mut() {
                    object.insert("error_code".into(), serde_json::json!(""));
                }
                value
            }
            Ok(None) => serde_json::json!({
                "run_id": request.run_id,
                "nodes": Vec::<serde_json::Value>::new(),
                "state": "unknown_state",
                "error_code": "unknown_run",
            }),
            Err(error) => serde_json::json!({
                "run_id": request.run_id,
                "nodes": Vec::<serde_json::Value>::new(),
                "state": "unknown_state",
                "error_code": error.code(),
            }),
        }
    }

    pub(crate) async fn dispatch_cancel_workflow(
        &self,
        request: generated::CancelWorkflow,
    ) -> serde_json::Value {
        let now_ms = crate::task_memory::now_millis() as i64;
        let cancelled = self
            .journal
            .request_workflow_cancel(&request.run_id, now_ms)
            .await
            .unwrap_or(false);
        if cancelled {
            let workspace = self.journal.workflow_run_workspace(&request.run_id).await;
            let _ = self
                .spawn_workflow_drive(request.run_id.clone(), workspace)
                .await;
        }
        serde_json::json!({
            "run_id": request.run_id,
            "cancelled": cancelled,
            "error_code": if cancelled { "" } else { "not_cancellable" },
        })
    }

    pub(crate) async fn dispatch_list_workflow_events(
        &self,
        request: generated::ListWorkflowEvents,
    ) -> serde_json::Value {
        let limit = if request.limit <= 0 {
            100usize
        } else {
            (request.limit as usize).min(500)
        };
        match self
            .journal
            .list_workflow_events(&request.run_id, request.after_sequence, limit)
            .await
        {
            Ok(events) => serde_json::json!({
                "run_id": request.run_id,
                "events": events
                    .into_iter()
                    .map(|event| serde_json::json!({
                        "sequence": event.run_sequence,
                        "node_id": event.node_id,
                        "event_type": event.event_type,
                        "payload": event.payload_json,
                        "created_at_ms": event.created_at_ms,
                    }))
                    .collect::<Vec<_>>(),
                "error_code": "",
            }),
            Err(error) => serde_json::json!({
                "run_id": request.run_id,
                "events": Vec::<serde_json::Value>::new(),
                "error_code": error.to_string(),
            }),
        }
    }

    /// Returns the fixed Core-owned guided recipe catalog without runtime data.
    pub(crate) fn dispatch_list_capability_recipes(&self) -> serde_json::Value {
        match crate::capability_recipes::catalog() {
            Ok(recipes) => serde_json::json!({
                "catalog_version": crate::capability_recipes::CATALOG_VERSION,
                "recipes": recipes,
                "error_code": "",
            }),
            Err(error) => serde_json::json!({
                "catalog_version": crate::capability_recipes::CATALOG_VERSION,
                "recipes": [],
                "error_code": error.code(),
            }),
        }
    }

    /// Validates one recipe against the exact current workflow owner and policy.
    pub(crate) fn dispatch_preflight_capability_recipe(
        &self,
        request: generated::PreflightCapabilityRecipe,
    ) -> serde_json::Value {
        let inputs = match capability_recipe_inputs(&request.inputs) {
            Ok(inputs) => inputs,
            Err(code) => return capability_recipe_preflight_failure(code),
        };
        let parent = workflow_parent_capabilities();
        let preflight = crate::capability_recipes::preflight(
            &request.recipe_id,
            request.recipe_version,
            &request.recipe_hash,
            &inputs,
            &request.workspace_path,
            &self.workflow_registry,
            &parent,
        );
        match serde_json::to_value(&preflight) {
            Ok(mut value) => {
                let error_code = if matches!(
                    preflight.state,
                    crate::capability_recipes::CapabilityRecipePreflightState::Ready
                        | crate::capability_recipes::CapabilityRecipePreflightState::ReadyWithWarnings
                ) {
                    String::new()
                } else {
                    preflight.reason_codes.first().cloned().unwrap_or_default()
                };
                if let Some(object) = value.as_object_mut() {
                    object.insert("error_code".into(), serde_json::json!(error_code));
                }
                value
            }
            Err(_) => capability_recipe_preflight_failure("serialization_failed"),
        }
    }

    /// Revalidates a confirmed preflight and atomically starts its existing workflow.
    pub(crate) async fn dispatch_start_capability_recipe(
        &self,
        request: generated::StartCapabilityRecipe,
    ) -> serde_json::Value {
        if !valid_bounded_recipe_text(&request.idempotency_key, 256)
            || request.idempotency_key.trim().is_empty()
        {
            return capability_recipe_start_failure("invalid_idempotency_key");
        }
        let inputs = match capability_recipe_inputs(&request.inputs) {
            Ok(inputs) => inputs,
            Err(code) => return capability_recipe_start_failure(code),
        };
        let parent = workflow_parent_capabilities();
        let preflight = crate::capability_recipes::preflight(
            &request.recipe_id,
            request.recipe_version,
            &request.recipe_hash,
            &inputs,
            &request.workspace_path,
            &self.workflow_registry,
            &parent,
        );
        if !matches!(
            preflight.state,
            crate::capability_recipes::CapabilityRecipePreflightState::Ready
                | crate::capability_recipes::CapabilityRecipePreflightState::ReadyWithWarnings
        ) {
            return capability_recipe_start_failure(
                preflight
                    .reason_codes
                    .first()
                    .map(String::as_str)
                    .unwrap_or("preflight_not_ready"),
            );
        }
        if request.preflight_hash != preflight.preflight_hash {
            return capability_recipe_start_failure("stale_preflight");
        }
        let Some(binding) = preflight.workflow_binding.as_ref() else {
            return capability_recipe_start_failure("workflow_binding_missing");
        };
        let Some(template) = crate::workflow_templates::template(&binding.template_id) else {
            return capability_recipe_start_failure("workflow_template_unavailable");
        };
        if template.version != binding.template_version
            || template.graph().canonical_hash() != binding.template_graph_hash
        {
            return capability_recipe_start_failure("workflow_revision_mismatch");
        }
        let graph = match template.instantiate(&inputs) {
            Ok(graph) => graph,
            Err(error) => return capability_recipe_start_failure(error.code()),
        };
        let graph_hash = match self.workflow_registry.expand_subgraphs(&graph) {
            Ok(expanded) => expanded.canonical_hash(),
            Err(_) => return capability_recipe_start_failure("workflow_binding_changed"),
        };
        if graph_hash != preflight.run_graph_hash {
            return capability_recipe_start_failure("stale_preflight");
        }

        let mut run_digest = sha2::Sha256::new();
        run_digest.update(request.recipe_id.as_bytes());
        run_digest.update([0]);
        run_digest.update(request.recipe_version.to_le_bytes());
        run_digest.update([0]);
        run_digest.update(request.idempotency_key.as_bytes());
        let run_id = format!("recipe-{}", hex::encode(&run_digest.finalize()[..16]));
        let expected_link = evohime_local_storage::capability_recipe_store::RecipeRunLink {
            run_id: run_id.clone(),
            recipe_id: request.recipe_id.clone(),
            recipe_version: request.recipe_version,
            recipe_hash: preflight.recipe_hash.clone(),
            template_id: binding.template_id.clone(),
            template_version: binding.template_version,
            template_graph_hash: binding.template_graph_hash.clone(),
            run_graph_hash: preflight.run_graph_hash.clone(),
            input_hash: preflight.input_hash.clone(),
            workspace_hash: preflight.workspace_hash.clone(),
            idempotency_key: request.idempotency_key.clone(),
            created_at_ms: 0,
        };
        match self
            .journal
            .capability_recipe_run_by_idempotency_key(
                &request.recipe_id,
                request.recipe_version,
                &request.idempotency_key,
            )
            .await
        {
            Ok(Some(existing)) => {
                return if capability_recipe_link_matches(&existing, &expected_link) {
                    capability_recipe_start_success(
                        &existing.run_id,
                        &existing.run_graph_hash,
                        true,
                    )
                } else {
                    capability_recipe_start_failure("idempotency_conflict")
                };
            }
            Ok(None) => {}
            Err(_) => return capability_recipe_start_failure("storage_error"),
        }

        let start = crate::workflow_runtime::StartWorkflowRequest {
            run_id: run_id.clone(),
            task_id: run_id.clone(),
            workspace_path: request.workspace_path.clone(),
            template_id: binding.template_id.clone(),
            template_version: binding.template_version,
            inputs,
            graph,
            parent,
        };
        let Some(permit) = self.background_tasks.try_acquire() else {
            return capability_recipe_start_failure("background_task_capacity_exhausted");
        };
        let driver_runtime = self.workflow_runtime(&request.workspace_path);
        let driver_run_id = run_id.clone();
        let (drive_tx, drive_rx) = tokio::sync::oneshot::channel::<()>();
        self.background_tasks
            .spawn_reserved(permit, async move {
                if drive_rx.await.is_ok() {
                    let _ = driver_runtime.drive(&driver_run_id).await;
                }
            })
            .await;
        let mut recipe_link = expected_link;
        recipe_link.created_at_ms = crate::task_memory::now_millis() as i64;
        let runtime = self.workflow_runtime(&request.workspace_path);
        match runtime.start_guided(start, recipe_link.clone()).await {
            Ok(started_run_id) => {
                let _ = drive_tx.send(());
                capability_recipe_start_success(&started_run_id, &recipe_link.run_graph_hash, false)
            }
            Err(error) => {
                drop(drive_tx);
                if let Ok(Some(existing)) = self
                    .journal
                    .capability_recipe_run_by_idempotency_key(
                        &recipe_link.recipe_id,
                        recipe_link.recipe_version,
                        &recipe_link.idempotency_key,
                    )
                    .await
                {
                    if capability_recipe_link_matches(&existing, &recipe_link) {
                        return capability_recipe_start_success(
                            &existing.run_id,
                            &existing.run_graph_hash,
                            true,
                        );
                    }
                }
                capability_recipe_start_failure(error.code())
            }
        }
    }

    /// Returns safe recipe attribution plus the existing bounded workflow projection.
    pub(crate) async fn dispatch_capability_recipe_run(
        &self,
        request: generated::GetCapabilityRecipeRun,
    ) -> serde_json::Value {
        let link = match self
            .journal
            .capability_recipe_run_by_workflow(&request.run_id)
            .await
        {
            Ok(Some(link)) => link,
            Ok(None) => return capability_recipe_run_failure(&request.run_id, "not_recipe_run"),
            Err(_) => return capability_recipe_run_failure(&request.run_id, "storage_error"),
        };
        let workspace = self.journal.workflow_run_workspace(&request.run_id).await;
        let runtime = self.workflow_runtime(&workspace);
        match runtime.projection(&request.run_id).await {
            Ok(Some(projection)) => serde_json::json!({
                "recipe_run": {
                    "run_id": link.run_id,
                    "recipe_id": link.recipe_id,
                    "recipe_version": link.recipe_version,
                    "recipe_hash": link.recipe_hash,
                    "template_id": link.template_id,
                    "template_version": link.template_version,
                    "template_graph_hash": link.template_graph_hash,
                    "run_graph_hash": link.run_graph_hash,
                    "input_hash": link.input_hash,
                    "workspace_hash": link.workspace_hash,
                    "created_at_ms": link.created_at_ms,
                },
                "run": projection,
                "replay_options": capability_recipe_replay_options(),
                "error_code": "",
            }),
            Ok(None) => capability_recipe_run_failure(&request.run_id, "unknown_run"),
            Err(error) => capability_recipe_run_failure(&request.run_id, error.code()),
        }
    }

    /// Forks a completed recipe run's pinned base template into a new scoped Builder draft.
    pub(crate) async fn dispatch_fork_capability_recipe_run(
        &self,
        request: generated::ForkCapabilityRecipeRun,
    ) -> serde_json::Value {
        let source_run_id = if valid_bounded_recipe_text(&request.run_id, 128) {
            request.run_id.as_str()
        } else {
            ""
        };
        if !valid_bounded_recipe_text(&request.run_id, 128)
            || request.run_id.trim().is_empty()
            || !valid_bounded_recipe_text(&request.idempotency_key, 256)
            || request.idempotency_key.trim().is_empty()
        {
            return capability_recipe_fork_failure(source_run_id, "invalid_request");
        }
        let link = match self
            .journal
            .capability_recipe_run_by_workflow(&request.run_id)
            .await
        {
            Ok(Some(link)) => link,
            Ok(None) => return capability_recipe_fork_failure(source_run_id, "not_recipe_run"),
            Err(_) => return capability_recipe_fork_failure(source_run_id, "storage_error"),
        };
        let run = match self.journal.workflow_run(&request.run_id).await {
            Ok(Some(run))
                if run.state == evohime_local_storage::workflow_store::RunState::Completed =>
            {
                run
            }
            Ok(Some(_)) => {
                return capability_recipe_fork_failure(source_run_id, "run_not_successful")
            }
            Ok(None) => return capability_recipe_fork_failure(source_run_id, "unknown_run"),
            Err(_) => return capability_recipe_fork_failure(source_run_id, "storage_error"),
        };
        let Some(recipe) = crate::capability_recipes::descriptor(&link.recipe_id)
            .ok()
            .flatten()
        else {
            return capability_recipe_fork_failure(source_run_id, "recipe_revision_unavailable");
        };
        let Some(binding) = recipe.workflow_binding.as_ref() else {
            return capability_recipe_fork_failure(source_run_id, "workflow_binding_unavailable");
        };
        if recipe.version != link.recipe_version
            || recipe.content_hash != link.recipe_hash
            || binding.template_id != link.template_id
            || binding.template_version != link.template_version
            || binding.template_graph_hash != link.template_graph_hash
            || run.graph_hash != link.run_graph_hash
        {
            return capability_recipe_fork_failure(source_run_id, "recipe_revision_unavailable");
        }
        let Some(template) = crate::workflow_templates::template(&link.template_id) else {
            return capability_recipe_fork_failure(source_run_id, "workflow_template_unavailable");
        };
        if template.version != link.template_version
            || template.graph().canonical_hash() != link.template_graph_hash
        {
            return capability_recipe_fork_failure(source_run_id, "workflow_revision_unavailable");
        }
        let workspace = self.journal.workflow_run_workspace(&request.run_id).await;
        if workspace.trim().is_empty() || workspace.len() > 32 * 1024 {
            return capability_recipe_fork_failure(source_run_id, "workspace_unavailable");
        }
        let actual_workspace_hash = hex::encode(sha2::Sha256::digest(workspace.as_bytes()));
        if actual_workspace_hash != link.workspace_hash {
            return capability_recipe_fork_failure(source_run_id, "workspace_revision_mismatch");
        }

        let mut graph = template.graph().clone();
        for node in &mut graph.nodes {
            match &mut node.node_type {
                crate::workflow::NodeType::Child { child } => {
                    child.grants.clear();
                    child.context_allowlist.clear();
                    child.artifact_allowlist.clear();
                }
                crate::workflow::NodeType::Tool { .. }
                | crate::workflow::NodeType::McpTool { .. }
                | crate::workflow::NodeType::IntegrationAction { .. }
                | crate::workflow::NodeType::Subgraph { .. } => {
                    return capability_recipe_fork_failure(
                        source_run_id,
                        "fork_requires_owner_rebinding",
                    );
                }
                _ => {}
            }
        }
        let layout = crate::visual_workflow_builder::WorkflowLayout {
            nodes: graph
                .nodes
                .iter()
                .enumerate()
                .map(|(index, node)| crate::visual_workflow_builder::LayoutNode {
                    node_id: node.id.clone(),
                    x: ((index % 4) as i32) * 240,
                    y: ((index / 4) as i32) * 160,
                })
                .collect(),
        };
        let definition = crate::visual_workflow_builder::VisualWorkflowBuilderDefinition {
            contract_version: crate::visual_workflow_builder::BUILDER_CONTRACT_VERSION.into(),
            graph,
            layout,
        };
        if definition.validate().is_err() {
            return capability_recipe_fork_failure(source_run_id, "invalid_fork_definition");
        }
        let definition_json = match serde_json::to_vec(&definition) {
            Ok(json) if json.len() <= crate::visual_workflow_builder::MAX_DRAFT_BYTES => json,
            Ok(_) => {
                return capability_recipe_fork_failure(source_run_id, "fork_definition_too_large")
            }
            Err(_) => return capability_recipe_fork_failure(source_run_id, "serialization_failed"),
        };
        let layout_json = match serde_json::to_vec(&definition.layout) {
            Ok(json) => json,
            Err(_) => return capability_recipe_fork_failure(source_run_id, "serialization_failed"),
        };
        let idempotency_hash =
            hex::encode(sha2::Sha256::digest(request.idempotency_key.as_bytes()));
        let mut draft_digest = sha2::Sha256::new();
        draft_digest.update(request.run_id.as_bytes());
        draft_digest.update([0]);
        draft_digest.update(request.idempotency_key.as_bytes());
        let draft_id = format!(
            "recipe-fork-{}",
            hex::encode(&draft_digest.finalize()[..16])
        );
        let strategy_pin = {
            let database = self.journal.database().lock().await;
            match crate::prompt_strategy::recover_run_selection(
                database.connection(),
                &request.run_id,
            ) {
                Ok(Some((snapshot, profile))) => Some(serde_json::json!({
                    "profile": crate::prompt_strategy::PromptStrategyRef::from(&profile),
                    "selection_snapshot_id": snapshot.snapshot_id,
                    "selection_snapshot_hash": snapshot.content_hash,
                })),
                Ok(None) => None,
                Err(_) => {
                    return capability_recipe_fork_failure(
                        source_run_id,
                        "strategy_pin_unavailable",
                    )
                }
            }
        };
        let provenance_json = match serde_json::to_vec(&serde_json::json!({
            "source": "capability_recipe",
            "recipe_id": link.recipe_id,
            "recipe_version": link.recipe_version,
            "recipe_hash": link.recipe_hash,
            "source_run_id": link.run_id,
            "template_id": link.template_id,
            "template_version": link.template_version,
            "template_graph_hash": link.template_graph_hash,
            "prompt_strategy_pin": strategy_pin,
            "idempotency_key_hash": idempotency_hash,
        })) {
            Ok(json) => json,
            Err(_) => return capability_recipe_fork_failure(source_run_id, "serialization_failed"),
        };
        let execution_hash = definition.execution_hash();
        let layout_hash = definition.layout_hash();
        {
            let database = self.journal.database().lock().await;
            match evohime_local_storage::visual_workflow_builder_store::read_draft(
                database.connection(),
                &draft_id,
                &workspace,
            ) {
                Ok(Some((revision, existing_json, existing_hash, existing_layout_hash))) => {
                    let existing_provenance =
                        evohime_local_storage::visual_workflow_builder_store::read_draft_provenance(
                            database.connection(),
                            &draft_id,
                            &workspace,
                        );
                    if existing_json == definition_json
                        && existing_hash == execution_hash
                        && existing_layout_hash == layout_hash
                        && existing_provenance.ok().flatten().as_deref()
                            == Some(provenance_json.as_slice())
                    {
                        return capability_recipe_fork_success(
                            source_run_id,
                            &draft_id,
                            revision,
                            &execution_hash,
                            &layout_hash,
                            true,
                        );
                    }
                    return capability_recipe_fork_failure(source_run_id, "idempotency_conflict");
                }
                Ok(None) => {}
                Err(_) => return capability_recipe_fork_failure(source_run_id, "storage_error"),
            }
            match evohime_local_storage::visual_workflow_builder_store::save_draft(
                database.connection(),
                evohime_local_storage::visual_workflow_builder_store::SaveDraft {
                    draft_id: &draft_id,
                    owner_scope: &workspace,
                    expected_revision: 0,
                    definition_json: &definition_json,
                    layout_json: &layout_json,
                    execution_hash: &execution_hash,
                    layout_hash: &layout_hash,
                    composer_provenance_json: Some(&provenance_json),
                    updated_at_ms: crate::task_memory::now_millis() as i64,
                },
            ) {
                Ok(Ok(revision)) => capability_recipe_fork_success(
                    source_run_id,
                    &draft_id,
                    revision,
                    &execution_hash,
                    &layout_hash,
                    false,
                ),
                Ok(Err("stale_revision")) => {
                    if let Ok(Some((
                        revision,
                        existing_json,
                        existing_hash,
                        existing_layout_hash,
                    ))) = evohime_local_storage::visual_workflow_builder_store::read_draft(
                        database.connection(),
                        &draft_id,
                        &workspace,
                    ) {
                        let existing_provenance =
                            evohime_local_storage::visual_workflow_builder_store::read_draft_provenance(
                                database.connection(),
                                &draft_id,
                                &workspace,
                            );
                        if existing_json == definition_json
                            && existing_hash == execution_hash
                            && existing_layout_hash == layout_hash
                            && existing_provenance.ok().flatten().as_deref()
                                == Some(provenance_json.as_slice())
                        {
                            capability_recipe_fork_success(
                                source_run_id,
                                &draft_id,
                                revision,
                                &execution_hash,
                                &layout_hash,
                                true,
                            )
                        } else {
                            capability_recipe_fork_failure(source_run_id, "idempotency_conflict")
                        }
                    } else {
                        capability_recipe_fork_failure(source_run_id, "storage_error")
                    }
                }
                Ok(Err(code)) => capability_recipe_fork_failure(source_run_id, code),
                Err(_) => capability_recipe_fork_failure(source_run_id, "storage_error"),
            }
        }
    }

    pub(crate) async fn dispatch_visual_workflow_builder(
        &self,
        request: generated::VisualWorkflowBuilderCommand,
    ) -> serde_json::Value {
        if request.operation == "catalog" {
            let expected_service = evohime_service_contract::ServiceHandler::descriptor(
                &evohime_workflow::WorkflowEngineService::new(),
            );
            let registered_service = self
                .module_registry
                .list_modules()
                .into_iter()
                .find(|module| module.service_id == expected_service.service_id);
            let ready_capabilities = self.module_registry.list_ready_capabilities();
            let blocks = self
                .workflow_registry
                .blocks()
                .map(|block| {
                    let contract_hashes =
                        crate::workflow_runtime::workflow_block_contract_hashes(block);
                    let (input_schema_hash, output_schema_hash, descriptor_hash) =
                        contract_hashes.as_ref().cloned().unwrap_or_default();
                    let adapter_id = format!("workflow.{}", block.action_kind);
                    let capability_id = match block.action_kind.as_str() {
                        "child" => Some(
                            evohime_workflow::node_execution_plan::CHILD_DELEGATE_PLAN_CAPABILITY,
                        ),
                        "context_provider" | "mcp_tool" => Some(
                            evohime_workflow::node_execution_plan::NODE_EXECUTION_PLAN_CAPABILITY,
                        ),
                        _ => None,
                    };
                    let expected_capability = capability_id.and_then(|name| {
                        expected_service
                            .capabilities
                            .iter()
                            .find(|capability| capability.name == name)
                    });
                    let actual_capability = capability_id.and_then(|name| {
                        ready_capabilities.iter().find(|(_, cap)| cap.name == name)
                    });
                    let module_present = registered_service.is_some();
                    let module_ready = registered_service.as_ref().is_some_and(|module| {
                        matches!(
                            &module.availability,
                            crate::module_registry::ModuleAvailability::Ready
                        )
                    });
                    let service_version_matches = registered_service.as_ref().is_some_and(
                        |module| module.version == expected_service.version,
                    );
                    let capability_matches = expected_capability
                        .zip(actual_capability)
                        .is_some_and(|(expected, (owner, actual))| {
                            owner == &expected_service.service_id && expected == actual
                        });
                    let compatible = contract_hashes.is_ok()
                        && service_version_matches
                        && capability_matches;
                    let (lifecycle_state, compatibility_state, reason_code) = if contract_hashes.is_err() {
                        ("unavailable", "unavailable", "workflow_descriptor_invalid")
                    } else if capability_id.is_none() || expected_capability.is_none() {
                        ("not_evaluated", "not_evaluated", "adapter_availability_not_evaluated")
                    } else if !module_present {
                        ("unavailable", "unavailable", "workflow_engine_not_registered")
                    } else if !module_ready || actual_capability.is_none() {
                        ("unavailable", "unavailable", "workflow_engine_unavailable")
                    } else if !compatible {
                        ("incompatible", "incompatible", "workflow_engine_contract_changed")
                    } else {
                        // This proves the configured service planning capability, not
                        // authorization, health of the eventual external target, or signature.
                        ("available", "compatible", "")
                    };
                    serde_json::json!({
                        "block_id": block.block_id,
                        "block_version": block.block_version,
                        "display_name": block.display_name,
                        "description": block.description,
                        "action_kind": block.action_kind,
                        "adapter_id": adapter_id,
                        "capability_id": capability_id.unwrap_or(""),
                        "input_schema_hash": input_schema_hash,
                        "output_schema_hash": output_schema_hash,
                        "descriptor_hash": descriptor_hash,
                        "service_id": actual_capability.map(|(owner, _)| owner.as_str()).unwrap_or(""),
                        "service_version": actual_capability.and_then(|(owner, _)| registered_service.as_ref().filter(|module| &module.service_id == owner)).map(|module| module.version.as_str()).unwrap_or(""),
                        "service_capability_id": actual_capability.map(|(_, capability)| capability.name.as_str()).unwrap_or(""),
                        "required_service_permissions": actual_capability.map(|(_, capability)| capability.required_permissions.as_slice()).unwrap_or(&[]),
                        "registration_state": if capability_id.is_none() { "not_evaluated" } else if module_present { "registered" } else { "unavailable" },
                        "compatibility_state": compatibility_state,
                        "lifecycle_state": lifecycle_state,
                        "trust_owner": "Core.ModuleRegistry",
                        "trust_state": if capability_id.is_none() { "not_evaluated" } else if module_present { "registration_only" } else { "unavailable" },
                        "signature_status": "not_exposed_by_module_registry",
                        "reason_code": reason_code,
                        "inputs": block.inputs,
                        "outputs": block.outputs
                    })
                })
                .collect::<Vec<_>>();
            return serde_json::json!({"schema_version":1,"request_id":request.request_id,"status":"catalog","draft_id":request.draft_id,"revision":0,"execution_hash":"","layout_hash":"","handoff_handle":"","error_code":"","truncated":false,"blocks":blocks});
        }
        if request.operation == "recover" {
            let database = self.journal.database().lock().await;
            return match evohime_local_storage::visual_workflow_builder_store::read_draft(
                database.connection(),
                &request.draft_id,
                &request.owner_scope,
            ) {
                Ok(Some((revision, definition_json, execution_hash, layout_hash)))
                    if definition_json.len() <= crate::visual_workflow_builder::MAX_DRAFT_BYTES =>
                {
                    match String::from_utf8(definition_json) {
                        Ok(draft_json) => serde_json::json!({
                            "schema_version": 1,
                            "request_id": request.request_id,
                            "status": "recovered",
                            "draft_id": request.draft_id,
                            "revision": revision,
                            "execution_hash": execution_hash,
                            "layout_hash": layout_hash,
                            "draft_json": draft_json,
                            "handoff_handle": "",
                            "error_code": "",
                            "truncated": false,
                        }),
                        Err(_) => {
                            serde_json::json!({"schema_version":1,"request_id":request.request_id,"status":"corrupt","draft_id":request.draft_id,"revision":0,"execution_hash":"","layout_hash":"","draft_json":"","handoff_handle":"","error_code":"corrupt_draft","truncated":false})
                        }
                    }
                }
                Ok(Some(_)) => {
                    serde_json::json!({"schema_version":1,"request_id":request.request_id,"status":"corrupt","draft_id":request.draft_id,"revision":0,"execution_hash":"","layout_hash":"","draft_json":"","handoff_handle":"","error_code":"draft_too_large","truncated":false})
                }
                Ok(None) => {
                    serde_json::json!({"schema_version":1,"request_id":request.request_id,"status":"missing","draft_id":request.draft_id,"revision":0,"execution_hash":"","layout_hash":"","draft_json":"","handoff_handle":"","error_code":"unknown_draft","truncated":false})
                }
                Err(_) => {
                    serde_json::json!({"schema_version":1,"request_id":request.request_id,"status":"corrupt","draft_id":request.draft_id,"revision":0,"execution_hash":"","layout_hash":"","draft_json":"","handoff_handle":"","error_code":"storage_error","truncated":false})
                }
            };
        }
        if request.operation == "inspect" {
            let run_id = String::from_utf8(request.payload.to_vec()).unwrap_or_default();
            let workspace = self.journal.workflow_run_workspace(&run_id).await;
            let runtime = self.workflow_runtime(&workspace);
            return match runtime.projection(&run_id).await {
                Ok(Some(projection)) => {
                    let value = serde_json::to_value(projection).unwrap_or_default();
                    serde_json::json!({"schema_version":1,"request_id":request.request_id,"status":"inspected","draft_id":request.draft_id,"revision":request.expected_revision,"execution_hash":"","layout_hash":"","handoff_handle":"","error_code":"","truncated":false,"projection":value})
                }
                Ok(None) => {
                    serde_json::json!({"schema_version":1,"request_id":request.request_id,"status":"unknown","draft_id":request.draft_id,"revision":0,"execution_hash":"","layout_hash":"","handoff_handle":"","error_code":"unknown_run","truncated":false})
                }
                Err(_error) => {
                    serde_json::json!({"schema_version":1,"request_id":request.request_id,"status":"error","draft_id":request.draft_id,"revision":0,"execution_hash":"","layout_hash":"","handoff_handle":"","error_code":"runtime_error","truncated":false})
                }
            };
        }
        if request.operation == "edit" {
            let database = self.journal.database().lock().await;
            let draft = evohime_local_storage::visual_workflow_builder_store::read_draft(
                database.connection(),
                &request.draft_id,
                &request.owner_scope,
            );
            return match draft {
                Ok(Some((revision, definition_json, _, _)))
                    if revision == request.expected_revision =>
                {
                    let parsed = serde_json::from_slice::<
                        crate::visual_workflow_builder::VisualWorkflowBuilderDefinition,
                    >(&definition_json);
                    let command = serde_json::from_slice::<
                        crate::visual_workflow_builder::DraftCommand,
                    >(&request.payload);
                    match (parsed, command) {
                        (Ok(mut definition), Ok(command)) => match command
                            .apply(&mut definition)
                            .and_then(|_| self.validate_visual_workflow_definition(&definition))
                        {
                            Ok(()) => {
                                let definition_json =
                                    serde_json::to_vec(&definition).unwrap_or_default();
                                let layout_json =
                                    serde_json::to_vec(&definition.layout).unwrap_or_default();
                                let execution_hash = definition.execution_hash();
                                let layout_hash = definition.layout_hash();
                                match evohime_local_storage::visual_workflow_builder_store::save_draft(database.connection(), evohime_local_storage::visual_workflow_builder_store::SaveDraft { draft_id: &request.draft_id, owner_scope: &request.owner_scope, expected_revision: revision, definition_json: &definition_json, layout_json: &layout_json, execution_hash: &execution_hash, layout_hash: &layout_hash, composer_provenance_json: None, updated_at_ms: crate::task_memory::now_millis() as i64 }) {
                                    Ok(Ok(next_revision)) => serde_json::json!({"schema_version":1,"request_id":request.request_id,"status":"edited","draft_id":request.draft_id,"revision":next_revision,"execution_hash":execution_hash,"layout_hash":layout_hash,"handoff_handle":"","error_code":"","truncated":false}),
                                    Ok(Err(code)) => serde_json::json!({"schema_version":1,"request_id":request.request_id,"status":"conflict","draft_id":request.draft_id,"revision":revision,"execution_hash":"","layout_hash":"","handoff_handle":"","error_code":code,"truncated":false}),
                                    Err(_) => serde_json::json!({"schema_version":1,"request_id":request.request_id,"status":"error","draft_id":request.draft_id,"revision":revision,"execution_hash":"","layout_hash":"","handoff_handle":"","error_code":"storage_error","truncated":false}),
                                }
                            }
                            Err(error) => {
                                serde_json::json!({"schema_version":1,"request_id":request.request_id,"status":"invalid","draft_id":request.draft_id,"revision":revision,"execution_hash":"","layout_hash":"","handoff_handle":"","error_code":error.to_string(),"truncated":false})
                            }
                        },
                        _ => {
                            serde_json::json!({"schema_version":1,"request_id":request.request_id,"status":"invalid","draft_id":request.draft_id,"revision":revision,"execution_hash":"","layout_hash":"","handoff_handle":"","error_code":"invalid_command","truncated":false})
                        }
                    }
                }
                Ok(Some((revision, _, _, _))) => {
                    serde_json::json!({"schema_version":1,"request_id":request.request_id,"status":"conflict","draft_id":request.draft_id,"revision":revision,"execution_hash":"","layout_hash":"","handoff_handle":"","error_code":"stale_revision","truncated":false})
                }
                Ok(None) => {
                    serde_json::json!({"schema_version":1,"request_id":request.request_id,"status":"error","draft_id":request.draft_id,"revision":0,"execution_hash":"","layout_hash":"","handoff_handle":"","error_code":"unknown_draft","truncated":false})
                }
                Err(_) => {
                    serde_json::json!({"schema_version":1,"request_id":request.request_id,"status":"error","draft_id":request.draft_id,"revision":0,"execution_hash":"","layout_hash":"","handoff_handle":"","error_code":"storage_error","truncated":false})
                }
            };
        }
        if request.operation == "issue_handoff" {
            let database = self.journal.database().lock().await;
            let draft = evohime_local_storage::visual_workflow_builder_store::read_draft(
                database.connection(),
                &request.draft_id,
                &request.owner_scope,
            );
            return match draft {
                Ok(Some((revision, _definition, execution_hash, _layout_hash))) => {
                    let handle = format!("builder-handoff:{}:{}", request.draft_id, revision);
                    let precondition = format!("{}:{}", revision, execution_hash);
                    let result =
                        evohime_local_storage::visual_workflow_builder_store::issue_handoff(
                            database.connection(),
                            evohime_local_storage::visual_workflow_builder_store::Handoff {
                                handle: &handle,
                                draft_id: &request.draft_id,
                                owner_scope: &request.owner_scope,
                                revision,
                                draft_hash: &execution_hash,
                                precondition: &precondition,
                                created_at_ms: crate::task_memory::now_millis() as i64,
                            },
                        );
                    serde_json::json!({"schema_version":1,"request_id":request.request_id,"status":if result.is_ok(){"handoff_issued"}else{"error"},"draft_id":request.draft_id,"revision":revision,"execution_hash":execution_hash,"layout_hash":"","handoff_handle":if result.is_ok(){handle}else{String::new()},"error_code":if result.is_ok(){""}else{"storage_error"},"truncated":false})
                }
                Ok(None) => {
                    serde_json::json!({"schema_version":1,"request_id":request.request_id,"status":"error","draft_id":request.draft_id,"revision":0,"execution_hash":"","layout_hash":"","handoff_handle":"","error_code":"unknown_draft","truncated":false})
                }
                Err(_) => {
                    serde_json::json!({"schema_version":1,"request_id":request.request_id,"status":"error","draft_id":request.draft_id,"revision":0,"execution_hash":"","layout_hash":"","handoff_handle":"","error_code":"storage_error","truncated":false})
                }
            };
        }
        if request.operation == "publish" {
            let handle = String::from_utf8(request.payload.to_vec()).unwrap_or_default();
            let database = self.journal.database().lock().await;
            let published =
                evohime_local_storage::visual_workflow_builder_store::publish_from_handoff(
                    database.connection(),
                    &handle,
                    &request.draft_id,
                    &request.owner_scope,
                    crate::task_memory::now_millis() as i64,
                );
            return match published {
                Ok(Ok((revision, _definition, execution_hash, layout_hash))) => {
                    serde_json::json!({"schema_version":1,"request_id":request.request_id,"status":"published","draft_id":request.draft_id,"revision":revision,"execution_hash":execution_hash,"layout_hash":layout_hash,"handoff_handle":handle,"error_code":"","truncated":false})
                }
                Ok(Err(code)) => {
                    serde_json::json!({"schema_version":1,"request_id":request.request_id,"status":"conflict","draft_id":request.draft_id,"revision":request.expected_revision,"execution_hash":"","layout_hash":"","handoff_handle":"","error_code":code,"truncated":false})
                }
                Err(_) => {
                    serde_json::json!({"schema_version":1,"request_id":request.request_id,"status":"error","draft_id":request.draft_id,"revision":request.expected_revision,"execution_hash":"","layout_hash":"","handoff_handle":"","error_code":"storage_error","truncated":false})
                }
            };
        }
        if request.operation == "validate" || request.operation == "save" {
            match serde_json::from_slice::<
                crate::visual_workflow_builder::VisualWorkflowBuilderDefinition,
            >(&request.payload)
            {
                Ok(definition) => {
                    match self.validate_visual_workflow_definition(&definition) {
                        Ok(()) if request.operation == "validate" => {
                            return serde_json::json!({ "schema_version": 1, "request_id": request.request_id, "status": "valid", "draft_id": request.draft_id, "revision": request.expected_revision, "execution_hash": definition.execution_hash(), "layout_hash": definition.layout_hash(), "handoff_handle": "", "error_code": "", "truncated": false })
                        }
                        Ok(()) if request.operation == "save" => {
                            let database = self.journal.database().lock().await;
                            let graph_json = serde_json::to_vec(&definition).unwrap_or_default();
                            let layout_json =
                                serde_json::to_vec(&definition.layout).unwrap_or_default();
                            let result =
                            evohime_local_storage::visual_workflow_builder_store::save_draft(
                                database.connection(),
                                evohime_local_storage::visual_workflow_builder_store::SaveDraft { draft_id: &request.draft_id, owner_scope: &request.owner_scope, expected_revision: request.expected_revision, definition_json: &graph_json, layout_json: &layout_json, execution_hash: &definition.execution_hash(), layout_hash: &definition.layout_hash(), composer_provenance_json: None, updated_at_ms: crate::task_memory::now_millis() as i64 },
                            );
                            return match result {
                                Ok(Ok(revision)) => {
                                    serde_json::json!({ "schema_version": 1, "request_id": request.request_id, "status": "saved", "draft_id": request.draft_id, "revision": revision, "execution_hash": definition.execution_hash(), "layout_hash": definition.layout_hash(), "handoff_handle": "", "error_code": "", "truncated": false })
                                }
                                Ok(Err(code)) => {
                                    serde_json::json!({ "schema_version": 1, "request_id": request.request_id, "status": "conflict", "draft_id": request.draft_id, "revision": request.expected_revision, "execution_hash": "", "layout_hash": "", "handoff_handle": "", "error_code": code, "truncated": false })
                                }
                                Err(_) => {
                                    serde_json::json!({ "schema_version": 1, "request_id": request.request_id, "status": "error", "draft_id": request.draft_id, "revision": request.expected_revision, "execution_hash": "", "layout_hash": "", "handoff_handle": "", "error_code": "storage_error", "truncated": false })
                                }
                            };
                        }
                        Ok(()) => {
                            return serde_json::json!({ "schema_version": 1, "request_id": request.request_id, "status": "valid", "draft_id": request.draft_id, "revision": request.expected_revision, "execution_hash": definition.execution_hash(), "layout_hash": definition.layout_hash(), "handoff_handle": "", "error_code": "", "truncated": false })
                        }
                        Err(error) => {
                            return serde_json::json!({ "schema_version": 1, "request_id": request.request_id, "status": "invalid", "draft_id": request.draft_id, "revision": request.expected_revision, "execution_hash": "", "layout_hash": "", "handoff_handle": "", "error_code": error.to_string(), "truncated": false })
                        }
                    }
                }
                Err(_) => {
                    return serde_json::json!({ "schema_version": 1, "request_id": request.request_id, "status": "invalid", "draft_id": request.draft_id, "revision": request.expected_revision, "execution_hash": "", "layout_hash": "", "handoff_handle": "", "error_code": "invalid_payload", "truncated": false })
                }
            }
        }
        serde_json::json!({
            "schema_version": 1,
            "request_id": request.request_id,
            "status": "unavailable",
            "draft_id": request.draft_id,
            "revision": 0,
            "execution_hash": "",
            "layout_hash": "",
            "handoff_handle": "",
            "error_code": "builder_authoring_not_wired",
            "truncated": false,
        })
    }

    pub(crate) async fn dispatch_conversational_workflow_composer(
        &self,
        request: generated::ConversationalWorkflowComposerCommand,
    ) -> serde_json::Value {
        if request.idempotency_key.trim().is_empty() {
            return serde_json::json!({"schema_version":1,"request_id":request.request_id,"status":"invalid","draft_id":request.draft_id,"revision":request.expected_revision,"proposal_id":"","execution_hash":"","layout_hash":"","error_code":"missing_idempotency_key","projection_json":[],"truncated":false});
        }
        let command_hash =
            hex_encode(&[request.operation.as_bytes(), request.payload.as_ref()].concat());
        match self
            .journal
            .record_deduplicated(
                "workflow-composer",
                &request.idempotency_key,
                &command_hash,
                &[],
            )
            .await
        {
            Ok(Some(bytes)) => {
                if let Ok(value) = serde_json::from_slice(&bytes) {
                    return value;
                }
            }
            Err(_) => {
                return serde_json::json!({
                    "schema_version": 1,
                    "request_id": request.request_id,
                    "status": "conflict",
                    "draft_id": request.draft_id,
                    "revision": request.expected_revision,
                    "proposal_id": "",
                    "execution_hash": "",
                    "layout_hash": "",
                    "error_code": "idempotency_conflict",
                    "projection_json": [],
                    "truncated": false
                });
            }
            Ok(None) => {}
        }
        let result = self
            .dispatch_conversational_workflow_composer_inner(request.clone())
            .await;
        if let Ok(bytes) = serde_json::to_vec(&result) {
            let _ = self
                .journal
                .record_deduplicated(
                    "workflow-composer",
                    &request.idempotency_key,
                    &command_hash,
                    &bytes,
                )
                .await;
        }
        result
    }

    pub(crate) async fn dispatch_conversational_workflow_composer_inner(
        &self,
        request: generated::ConversationalWorkflowComposerCommand,
    ) -> serde_json::Value {
        use crate::conversational_workflow_composer as composer;
        let base = |status: &str, error: &str| {
            serde_json::json!({
                "schema_version": 1,
                "request_id": request.request_id,
                "status": status,
                "draft_id": request.draft_id,
                "revision": request.expected_revision,
                "proposal_id": "",
                "execution_hash": "",
                "layout_hash": "",
                "error_code": error,
                "projection_json": [],
                "truncated": false
            })
        };
        if request.schema_version != 0 && request.schema_version != 1 {
            return base("invalid", "unsupported_schema_version");
        }
        if request.owner_scope.trim().is_empty() || request.draft_id.trim().is_empty() {
            return base("invalid", "invalid_scope");
        }
        match request.operation.as_str() {
            "generate" => {
                let Ok(request_hash) = composer::request_hash(&request.payload) else {
                    return base("invalid", "request_too_large");
                };
                let Some(config) = self.gateway_config_snapshot() else {
                    return base("unavailable", "model_unavailable");
                };
                let Ok(gateway) = evohime_model_gateway::ModelGateway::from_config(&config) else {
                    return base("unavailable", "model_unavailable");
                };
                let prompt = String::from_utf8_lossy(&request.payload).into_owned();
                let messages = vec![
                    evohime_model_gateway::providers::ChatMessage::text(
                        evohime_model_gateway::providers::ChatRole::System,
                        "Return only JSON matching composer-proposal/v1 with schema_version, proposal_id, definition, assumptions. Never add tools, permissions, credentials or executable identities.",
                    ),
                    evohime_model_gateway::providers::ChatMessage::text(
                        evohime_model_gateway::providers::ChatRole::User,
                        prompt,
                    ),
                ];
                let routing = evohime_model_gateway::RoutingRequest {
                    required_capabilities: vec!["chat".into()],
                    max_cost_micros_per_1k_tokens: None,
                    max_latency_ms: Some(30_000),
                    required_privacy: evohime_model_gateway::PrivacyClass::Internal,
                    allow_fallback: true,
                    preferred_route: Some(config.default_route.clone()),
                    task_class: Some("workflow_composer".into()),
                    offline: false,
                    allow_cloud: true,
                    estimated_input_tokens: (request.payload.len() / 4) as u32,
                    quality_delta: 0.05,
                };
                let response = tokio::time::timeout(
                    std::time::Duration::from_secs(30),
                    gateway.chat_with_tools_with_policy_and_route(
                        evohime_model_gateway::RoutingMode::Balanced,
                        &routing,
                        self.selected_model.get().as_deref(),
                        &messages,
                        &[],
                    ),
                )
                .await;
                let content = match response {
                    Ok(Ok(result)) => result.result.content,
                    Ok(Err(_)) => return base("unavailable", "model_unavailable"),
                    Err(_) => return base("unavailable", "model_timeout"),
                };
                let Ok(proposal) = composer::parse_proposal(content.as_bytes()) else {
                    return base("invalid", "malformed_proposal");
                };
                let projection = serde_json::json!({
                    "proposal_id": proposal.proposal_id,
                    "assumptions": proposal.assumptions,
                    "definition": proposal.definition,
                    "request_hash": request_hash,
                    "requires_review": true,
                    "risk": "review_required",
                });
                let mut result = base("proposal", "");
                result["proposal_id"] = serde_json::json!(proposal.proposal_id);
                result["execution_hash"] = serde_json::json!(proposal.definition.execution_hash());
                result["layout_hash"] = serde_json::json!(proposal.definition.layout_hash());
                result["projection_json"] =
                    serde_json::to_vec(&projection).unwrap_or_default().into();
                result
            }
            "validate" => {
                let Ok(proposal) = composer::parse_proposal(&request.payload) else {
                    return base("invalid", "malformed_proposal");
                };
                if self
                    .validate_visual_workflow_definition(&proposal.definition)
                    .is_err()
                {
                    return base("invalid", "binding_rejected");
                }
                let mut result = base("valid", "");
                result["proposal_id"] = serde_json::json!(proposal.proposal_id);
                result["execution_hash"] = serde_json::json!(proposal.definition.execution_hash());
                result["layout_hash"] = serde_json::json!(proposal.definition.layout_hash());
                result["projection_json"] = serde_json::to_vec(&serde_json::json!({"risk":"review_required","assumptions":proposal.assumptions})).unwrap_or_default().into();
                result
            }
            "save" => {
                let Ok(proposal) = composer::parse_proposal(&request.payload) else {
                    return base("invalid", "malformed_proposal");
                };
                if self
                    .validate_visual_workflow_definition(&proposal.definition)
                    .is_err()
                {
                    return base("invalid", "binding_rejected");
                }
                let definition_json = serde_json::to_vec(&proposal.definition).unwrap_or_default();
                let layout_json =
                    serde_json::to_vec(&proposal.definition.layout).unwrap_or_default();
                let execution_hash = proposal.definition.execution_hash();
                let layout_hash = proposal.definition.layout_hash();
                let database = self.journal.database().lock().await;
                let provenance_json = serde_json::to_vec(&composer::ComposerProvenance {
                    schema_version: composer::PROVENANCE_VERSION.into(),
                    request_hash: composer::request_hash(&request.payload).unwrap_or_default(),
                    proposal_hash: composer::canonical_proposal(&proposal)
                        .ok()
                        .map(|bytes| hex::encode(<sha2::Sha256 as sha2::Digest>::digest(bytes)))
                        .unwrap_or_default(),
                    catalog_hash: "core-workflow-registry-v1".into(),
                    model_route: "core-model-gateway".into(),
                    model_version: "bounded-v1".into(),
                })
                .ok();
                match evohime_local_storage::visual_workflow_builder_store::save_draft(
                    database.connection(),
                    evohime_local_storage::visual_workflow_builder_store::SaveDraft {
                        draft_id: &request.draft_id,
                        owner_scope: &request.owner_scope,
                        expected_revision: request.expected_revision,
                        definition_json: &definition_json,
                        layout_json: &layout_json,
                        execution_hash: &execution_hash,
                        layout_hash: &layout_hash,
                        composer_provenance_json: provenance_json.as_deref(),
                        updated_at_ms: crate::task_memory::now_millis() as i64,
                    },
                ) {
                    Ok(Ok(revision)) => {
                        let mut result = base("saved", "");
                        result["proposal_id"] = serde_json::json!(proposal.proposal_id);
                        result["revision"] = serde_json::json!(revision);
                        result["execution_hash"] = serde_json::json!(execution_hash);
                        result["layout_hash"] = serde_json::json!(layout_hash);
                        result
                    }
                    Ok(Err(code)) => base("conflict", code),
                    Err(_) => base("error", "storage_error"),
                }
            }
            "edit" => {
                let database = self.journal.database().lock().await;
                let Ok(Some((revision, definition_json, _, _))) =
                    evohime_local_storage::visual_workflow_builder_store::read_draft(
                        database.connection(),
                        &request.draft_id,
                        &request.owner_scope,
                    )
                else {
                    return base("error", "unknown_draft");
                };
                if revision != request.expected_revision {
                    return base("conflict", "stale_revision");
                }
                let Ok(mut definition) = serde_json::from_slice::<
                    crate::visual_workflow_builder::VisualWorkflowBuilderDefinition,
                >(&definition_json) else {
                    return base("error", "corrupt_draft");
                };
                let Ok(command) = serde_json::from_slice::<
                    crate::visual_workflow_builder::DraftCommand,
                >(&request.payload) else {
                    return base("invalid", "invalid_edit");
                };
                if composer::apply_edit(&mut definition, &command).is_err()
                    || self
                        .validate_visual_workflow_definition(&definition)
                        .is_err()
                {
                    return base("invalid", "binding_rejected");
                }
                let definition_json = serde_json::to_vec(&definition).unwrap_or_default();
                let layout_json = serde_json::to_vec(&definition.layout).unwrap_or_default();
                let execution_hash = definition.execution_hash();
                let layout_hash = definition.layout_hash();
                match evohime_local_storage::visual_workflow_builder_store::save_draft(
                    database.connection(),
                    evohime_local_storage::visual_workflow_builder_store::SaveDraft {
                        draft_id: &request.draft_id,
                        owner_scope: &request.owner_scope,
                        expected_revision: revision,
                        definition_json: &definition_json,
                        layout_json: &layout_json,
                        execution_hash: &execution_hash,
                        layout_hash: &layout_hash,
                        composer_provenance_json: None,
                        updated_at_ms: crate::task_memory::now_millis() as i64,
                    },
                ) {
                    Ok(Ok(next)) => {
                        let mut result = base("edited", "");
                        result["revision"] = serde_json::json!(next);
                        result["execution_hash"] = serde_json::json!(execution_hash);
                        result["layout_hash"] = serde_json::json!(layout_hash);
                        result
                    }
                    Ok(Err(code)) => base("conflict", code),
                    Err(_) => base("error", "storage_error"),
                }
            }
            "handoff" => {
                let database = self.journal.database().lock().await;
                let Ok(Some((revision, _, execution_hash, layout_hash))) =
                    evohime_local_storage::visual_workflow_builder_store::read_draft(
                        database.connection(),
                        &request.draft_id,
                        &request.owner_scope,
                    )
                else {
                    return base("error", "unknown_draft");
                };
                let handle = format!("composer-handoff:{}:{}", request.draft_id, revision);
                let precondition = format!("{}:{}", revision, execution_hash);
                let result = evohime_local_storage::visual_workflow_builder_store::issue_handoff(
                    database.connection(),
                    evohime_local_storage::visual_workflow_builder_store::Handoff {
                        handle: &handle,
                        draft_id: &request.draft_id,
                        owner_scope: &request.owner_scope,
                        revision,
                        draft_hash: &execution_hash,
                        precondition: &precondition,
                        created_at_ms: crate::task_memory::now_millis() as i64,
                    },
                );
                let mut value = base(
                    if result.is_ok() { "handoff" } else { "error" },
                    if result.is_ok() { "" } else { "storage_error" },
                );
                value["revision"] = serde_json::json!(revision);
                value["execution_hash"] = serde_json::json!(execution_hash);
                value["layout_hash"] = serde_json::json!(layout_hash);
                value["projection_json"] = serde_json::to_vec(
                    &serde_json::json!({"handoff_handle":handle,"save_precondition":precondition}),
                )
                .unwrap_or_default()
                .into();
                value
            }
            "discard" => base("discarded", ""),
            _ => base("unavailable", "composer_operation_unavailable"),
        }
    }

    pub(crate) fn validate_visual_workflow_definition(
        &self,
        definition: &crate::visual_workflow_builder::VisualWorkflowBuilderDefinition,
    ) -> Result<(), crate::visual_workflow_builder::BuilderError> {
        definition.validate()?;
        self.workflow_registry
            .validate_bindings(
                &definition.graph,
                &crate::workflow_registry::ParentCapabilities::default().unrestricted_context(),
            )
            .map_err(|_| crate::visual_workflow_builder::BuilderError::RegistryRejected)
    }
}

fn capability_recipe_inputs(
    values: &[generated::WorkflowInput],
) -> Result<std::collections::BTreeMap<String, String>, &'static str> {
    if values.len() > crate::capability_recipes::MAX_RECIPE_INPUTS {
        return Err("too_many_inputs");
    }
    let mut inputs = std::collections::BTreeMap::new();
    for input in values {
        if input.name.len() > 128
            || input.value.len() > crate::capability_recipes::MAX_RECIPE_INPUT_CHARS * 4
        {
            return Err("input_too_large");
        }
        if inputs
            .insert(input.name.clone(), input.value.clone())
            .is_some()
        {
            return Err("duplicate_input");
        }
    }
    Ok(inputs)
}

fn valid_bounded_recipe_text(value: &str, maximum: usize) -> bool {
    value.len() <= maximum && !value.chars().any(char::is_control)
}

fn capability_recipe_preflight_failure(code: &str) -> serde_json::Value {
    serde_json::json!({
        "catalog_version": crate::capability_recipes::CATALOG_VERSION,
        "recipe_id": "",
        "recipe_version": 0,
        "recipe_hash": "",
        "state": "invalid_definition",
        "reason_codes": [code],
        "workflow_binding": null,
        "input_hash": "",
        "workspace_hash": "",
        "run_graph_hash": "",
        "preview": [],
        "required_capabilities": [],
        "optional_capabilities": [],
        "revisions": [],
        "workflow_budget": null,
        "approval_points": [],
        "degraded_paths": [],
        "preflight_hash": "",
        "error_code": code,
    })
}

fn capability_recipe_start_failure(code: &str) -> serde_json::Value {
    serde_json::json!({
        "run_id": "",
        "state": "unknown_state",
        "graph_hash": "",
        "deduplicated": false,
        "error_code": code,
    })
}

fn capability_recipe_start_success(
    run_id: &str,
    graph_hash: &str,
    deduplicated: bool,
) -> serde_json::Value {
    serde_json::json!({
        "run_id": run_id,
        "state": "pending",
        "graph_hash": graph_hash,
        "deduplicated": deduplicated,
        "error_code": "",
    })
}

fn capability_recipe_link_matches(
    actual: &evohime_local_storage::capability_recipe_store::RecipeRunLink,
    expected: &evohime_local_storage::capability_recipe_store::RecipeRunLink,
) -> bool {
    actual.run_id == expected.run_id
        && actual.recipe_id == expected.recipe_id
        && actual.recipe_version == expected.recipe_version
        && actual.recipe_hash == expected.recipe_hash
        && actual.template_id == expected.template_id
        && actual.template_version == expected.template_version
        && actual.template_graph_hash == expected.template_graph_hash
        && actual.run_graph_hash == expected.run_graph_hash
        && actual.input_hash == expected.input_hash
        && actual.workspace_hash == expected.workspace_hash
        && actual.idempotency_key == expected.idempotency_key
}

fn capability_recipe_run_failure(run_id: &str, code: &str) -> serde_json::Value {
    serde_json::json!({
        "recipe_run": null,
        "run": {
            "run_id": run_id,
            "state": "unknown_state",
            "nodes": [],
            "error_code": code,
        },
        "error_code": code,
    })
}

fn capability_recipe_replay_options() -> serde_json::Value {
    serde_json::json!({
        "reproduce_exact": {
            "availability": "unavailable",
            "reason_code": "external_revision_pins_not_persisted",
        },
        "rerun_current_compatible": {
            "availability": "unavailable",
            "reason_code": "compatible_revision_delta_not_persisted",
        },
    })
}

fn capability_recipe_fork_failure(source_run_id: &str, code: &str) -> serde_json::Value {
    serde_json::json!({
        "status": "refused",
        "source_run_id": source_run_id,
        "draft_id": "",
        "revision": 0,
        "execution_hash": "",
        "layout_hash": "",
        "deduplicated": false,
        "error_code": code,
    })
}

fn capability_recipe_fork_success(
    source_run_id: &str,
    draft_id: &str,
    revision: u64,
    execution_hash: &str,
    layout_hash: &str,
    deduplicated: bool,
) -> serde_json::Value {
    serde_json::json!({
        "status": "draft_created",
        "source_run_id": source_run_id,
        "draft_id": draft_id,
        "revision": revision,
        "execution_hash": execution_hash,
        "layout_hash": layout_hash,
        "deduplicated": deduplicated,
        "error_code": "",
    })
}
