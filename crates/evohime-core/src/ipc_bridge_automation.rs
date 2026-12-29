use super::*;

pub(crate) struct ScheduledPresetContext {
    pub(crate) schedule_id: String,
    pub(crate) preset_id: String,
    pub(crate) preset_revision: u64,
    pub(crate) definition_id: String,
    pub(crate) definition_revision: u64,
    pub(crate) owner_scope: String,
    pub(crate) preset_content_hash: String,
    pub(crate) slot: String,
    pub(crate) chat_mode: String,
}

impl IpcBridge {
    pub(crate) fn workflow_runtime(
        &self,
        workspace_path: &str,
    ) -> crate::workflow_runtime::WorkflowRuntime {
        let mut adapter =
            crate::workflow_adapters::CoreNodeAdapter::new(self.journal.clone(), workspace_path)
                .with_module_registry(Some(self.module_registry.clone()));
        if let Some(tools) = &self.tools {
            adapter = adapter.with_tools(Arc::clone(tools));
        }
        let executor = crate::child_executor::RegisteredChildExecutor::new(
            self.journal.clone(),
            workspace_path,
        )
        .with_tools(self.tools.clone())
        .with_coordinator(self.coordinator.clone());
        adapter = adapter.with_child_executor(Arc::new(executor));
        crate::workflow_runtime::WorkflowRuntime::new(
            self.journal.clone(),
            Arc::clone(&self.workflow_registry),
            Arc::new(adapter),
            Arc::clone(&self.workflow_approvals)
                as Arc<dyn crate::workflow_runtime::WorkflowApprovalGate>,
            self.core_instance_id.clone(),
        )
    }

    /// Продолжает запуск в фоне. Команда IPC не ждёт выполнения графа:
    /// состояние durable, и оболочка забирает его отдельным `GetWorkflowRun`.
    pub(crate) async fn spawn_workflow_drive(
        &self,
        run_id: String,
        workspace_path: String,
    ) -> bool {
        let runtime = self.workflow_runtime(&workspace_path);
        self.background_tasks
            .try_spawn(async move {
                let _ = runtime.drive(&run_id).await;
            })
            .await
    }

    pub(crate) async fn start_invocation_preset(
        &self,
        preset: crate::invocation_presets::InvocationPreset,
        workspace_path: String,
        idempotency_key: String,
        scheduled: Option<ScheduledPresetContext>,
    ) -> Result<String, String> {
        preset.validate().map_err(|error| error.to_string())?;
        let Some(template) = crate::workflow_templates::template(&preset.workflow_id) else {
            return Err("unknown_workflow".into());
        };
        if template.version != preset.workflow_version {
            return Err("needs_migration".into());
        }
        if scheduled.is_some() && template.schedule_eligibility.as_str() == "unavailable" {
            return Err("schedule_ineligible".into());
        }
        let inputs = preset
            .input_values
            .iter()
            .map(|(key, value)| {
                value
                    .as_str()
                    .map(|value| (key.clone(), value.to_string()))
                    .ok_or_else(|| format!("non_string_input:{key}"))
            })
            .collect::<Result<std::collections::BTreeMap<_, _>, _>>()?;
        let graph = template
            .instantiate(&inputs)
            .map_err(|error| error.code().to_string())?;
        if graph.canonical_hash() != preset.workflow_definition_hash {
            return Err("workflow_definition_drift".into());
        }
        let identity = if let Some(context) = scheduled.as_ref() {
            if context.owner_scope != workspace_path
                || preset.owner_scope != context.owner_scope
                || preset.id != context.preset_id
                || preset.revision != context.preset_revision
                || preset.content_hash != context.preset_content_hash
            {
                return Err("scheduled_run_binding_conflict".into());
            }
            serde_json::to_vec(&(
                "scheduled-workflow-v1",
                &context.owner_scope,
                &workspace_path,
                &context.schedule_id,
                &context.definition_id,
                context.definition_revision,
                &preset.id,
                preset.revision,
                &preset.content_hash,
                &context.slot,
                &idempotency_key,
            ))
            .map_err(|_| "scheduled_run_binding_conflict".to_owned())?
        } else {
            format!("{}|{}|{}", preset.id, preset.revision, idempotency_key).into_bytes()
        };
        let digest = <sha2::Sha256 as sha2::Digest>::digest(&identity);
        let run_id = format!("preset-{}", hex_encode(&digest[..16]));
        let link = scheduled.map(|context| {
            evohime_local_storage::automation_store::ScheduledWorkflowLink {
                run_id: run_id.clone(),
                schedule_id: context.schedule_id,
                owner_scope: context.owner_scope,
                definition_id: context.definition_id,
                definition_revision: context.definition_revision,
                preset_id: context.preset_id,
                preset_revision: context.preset_revision,
                preset_content_hash: context.preset_content_hash,
                slot: context.slot,
                workspace_path: workspace_path.clone(),
                chat_mode: context.chat_mode,
                prompt: format!("Запуск расписания: {}", preset.name),
            }
        });
        let existing = self
            .journal
            .workflow_run(&run_id)
            .await
            .map_err(|_| "workflow_storage_unavailable".to_owned())?;
        if let Some(existing) = existing {
            if let Some(expected) = &link {
                let database = self.journal.database().lock().await;
                let actual = evohime_local_storage::automation_store::get_scheduled_workflow_link(
                    database.connection(),
                    &run_id,
                )
                .map_err(|_| "scheduled_run_binding_conflict".to_owned())?;
                let policy = serde_json::from_str::<serde_json::Value>(&existing.policy_json).ok();
                if actual.as_ref() != Some(expected)
                    || existing.task_id != run_id
                    || policy
                        .as_ref()
                        .and_then(|v| v.get("workspace_path"))
                        .and_then(serde_json::Value::as_str)
                        != Some(workspace_path.as_str())
                {
                    return Err("scheduled_run_binding_conflict".into());
                }
            }
            return Ok(run_id);
        }
        let runtime = self.workflow_runtime(&workspace_path);
        let start = crate::workflow_runtime::StartWorkflowRequest {
            run_id: run_id.clone(),
            task_id: run_id.clone(),
            workspace_path: workspace_path.clone(),
            template_id: template.template_id.clone(),
            template_version: template.version,
            inputs,
            graph,
            parent: workflow_parent_capabilities(),
        };
        let is_scheduled = link.is_some();
        let started = match link {
            Some(link) => runtime.start_scheduled(start, link).await,
            None => runtime.start(start).await,
        }
        .map_err(|error| error.code().to_string())?;
        if is_scheduled {
            let runtime = self.workflow_runtime(&workspace_path);
            let journal = self.journal.clone();
            let actual_run = started.clone();
            let spawned = self.background_tasks.try_spawn(async move {
                let _ = runtime.drive(&actual_run).await;
                // The durable workflow state, not the driver's Result, owns
                // terminal classification. Approval/restart can leave it pending.
                let mut database = journal.database().lock().await;
                if evohime_local_storage::automation_store::reconcile_scheduled_workflow_terminals(database.connection_mut()).is_err() {
                    tracing::warn!("scheduled workflow terminal projection unavailable");
                }
            }).await;
            if !spawned {
                // No fabricated terminal outcome for a durable pending run.
                return Err("background_capacity_exhausted".into());
            }
        } else if !self
            .spawn_workflow_drive(started.clone(), workspace_path)
            .await
        {
            return Err("background task capacity is exhausted".into());
        }
        Ok(started)
    }

    pub(crate) async fn dispatch_list_automation_schedules(
        &self,
        request: generated::ListAutomationSchedules,
    ) -> serde_json::Value {
        let owner_scope = request.owner_scope;
        if owner_scope.is_empty() || owner_scope.len() > crate::automation::MAX_ID_BYTES {
            return serde_json::json!({
                "schedules": [],
                "error_code": "invalid_owner_scope",
            });
        }
        let limit = request.limit.clamp(1, 256);
        let database = self.journal.database().lock().await;
        match evohime_local_storage::automation_store::list_schedules(
            database.connection(),
            &owner_scope,
            limit,
        ) {
            Ok(schedules) => {
                let mut projection = Vec::with_capacity(schedules.len());
                for schedule in schedules {
                    let chat_mode =
                        match evohime_local_storage::automation_store::get_schedule_chat_mode(
                            database.connection(),
                            &schedule.schedule_id,
                        ) {
                            Ok(mode) => mode,
                            Err(_) => {
                                return serde_json::json!({"schedules":[],"error_code":"schedule_chat_policy_unavailable"})
                            }
                        };
                    projection.push(serde_json::json!({
                        "schedule_id": schedule.schedule_id,
                        "definition_id": schedule.definition_id,
                        "revision": schedule.revision,
                        "owner_scope": schedule.owner_scope,
                        "hour": schedule.hour,
                        "minute": schedule.minute,
                        "timezone_minutes": schedule.timezone_minutes,
                        "missed_grace_ms": schedule.missed_grace_ms,
                        "enabled": schedule.enabled,
                        "last_slot": schedule.last_slot,
                        "preset_id": schedule.preset_id,
                        "preset_revision": schedule.preset_revision,
                        "preset_content_hash": schedule.preset_content_hash,
                        "workspace_path": schedule.workspace_path,
                        "chat_mode": chat_mode,
                    }));
                }
                let schedules = projection;
                serde_json::json!({"schedules":schedules,"error_code":""})
            }
            Err(error) => serde_json::json!({
                "schedules": [],
                "error_code": error.to_string(),
            }),
        }
    }

    pub(crate) async fn dispatch_save_automation_schedule(
        &self,
        request: generated::SaveAutomationSchedule,
    ) -> serde_json::Value {
        if request.schedule_id.is_empty()
            || request.schedule_id.len() > crate::automation::MAX_ID_BYTES
            || request.definition_id.is_empty()
            || request.owner_scope.is_empty()
            || request.owner_scope.len() > crate::automation::MAX_ID_BYTES
            || request.revision == 0
        {
            return serde_json::json!({
                "saved": false,
                "error_code": "invalid_schedule_identity",
            });
        }
        if request.hour > 23
            || request.minute > 59
            || !(-1_439..=1_439).contains(&request.timezone_minutes)
            || request.missed_grace_ms < 0
        {
            return serde_json::json!({
                "saved": false,
                "error_code": "invalid_schedule_policy",
            });
        }
        let chat_mode = (!request.chat_mode.is_empty()).then_some(request.chat_mode.as_str());
        if chat_mode.is_some_and(|mode| !matches!(mode, "new_per_run" | "shared")) {
            return serde_json::json!({ "saved": false, "error_code": "invalid_chat_mode" });
        }
        let mut database = self.journal.database().lock().await;
        if !request.preset_id.is_empty() {
            if request.workspace_path.is_empty() || request.owner_scope != request.workspace_path {
                return serde_json::json!({"saved":false,"error_code":"schedule_workspace_mismatch"});
            }
            let valid_preset = evohime_local_storage::invocation_presets_store::read_revision(
                database.connection(),
                &request.owner_scope,
                &request.preset_id,
                request.preset_revision,
            )
            .ok()
            .flatten()
            .and_then(|(content, hash, state)| {
                serde_json::from_str::<crate::invocation_presets::InvocationPreset>(&content)
                    .ok()
                    .filter(|preset| {
                        state == "ready"
                            && preset.owner_scope == request.owner_scope
                            && preset.id == request.preset_id
                            && preset.content_hash == request.preset_content_hash
                            && preset.canonical_content_hash().ok().as_deref()
                                == Some(hash.as_str())
                            && preset.revision == request.preset_revision
                    })
            });
            if valid_preset.is_none() {
                return serde_json::json!({"saved":false,"error_code":"invalid_preset_snapshot"});
            }
            let Some(preset) = valid_preset.as_ref() else {
                return serde_json::json!({"saved":false,"error_code":"invalid_preset_snapshot"});
            };
            if crate::workflow_templates::template(&preset.workflow_id).map_or(true, |template| {
                template.schedule_eligibility.as_str() == "unavailable"
            }) {
                return serde_json::json!({"saved":false,"error_code":"schedule_ineligible"});
            }
        }
        let mut definition = evohime_local_storage::automation_store::get_definition(
            database.connection(),
            &request.definition_id,
            request.revision,
            &request.owner_scope,
        );
        let expected_definition_id = if !request.preset_id.is_empty() {
            let digest = <sha2::Sha256 as sha2::Digest>::digest(
                format!(
                    "{}|{}|{}",
                    request.owner_scope, request.preset_id, request.preset_revision
                )
                .as_bytes(),
            );
            Some(format!("auto:{}", hex::encode(&digest[..8])))
        } else {
            None
        };
        if (!request.preset_id.is_empty()
            && expected_definition_id.as_deref() != Some(request.definition_id.as_str()))
            || (matches!(definition, Ok(None)) && request.preset_id.is_empty())
        {
            return serde_json::json!({ "saved": false, "error_code": "unknown_definition" });
        }
        if matches!(definition, Ok(None)) && !request.preset_id.is_empty() {
            let definition_json = serde_json::json!({
                "kind": "invocation_preset",
                "preset_id": &request.preset_id,
                "preset_revision": request.preset_revision,
                "preset_content_hash": &request.preset_content_hash,
            })
            .to_string();
            let definition_hash = hex::encode(<sha2::Sha256 as sha2::Digest>::digest(
                definition_json.as_bytes(),
            ));
            let record = evohime_local_storage::automation_store::AutomationDefinitionRecord {
                definition_id: request.definition_id.clone(),
                revision: request.revision,
                owner_scope: request.owner_scope.clone(),
                definition_json,
                definition_hash,
            };
            if let Err(error) = evohime_local_storage::automation_store::insert_definition(
                database.connection(),
                &record,
                now_ms(),
            ) {
                return serde_json::json!({ "saved": false, "error_code": error.to_string() });
            }
            definition = evohime_local_storage::automation_store::get_definition(
                database.connection(),
                &request.definition_id,
                request.revision,
                &request.owner_scope,
            );
        }
        match definition {
            Ok(None) => serde_json::json!({
                "saved": false,
                "error_code": "unknown_definition",
            }),
            Err(error) => serde_json::json!({
                "saved": false,
                "error_code": error.to_string(),
            }),
            Ok(Some(definition)) => {
                if !request.preset_id.is_empty() {
                    let expected = serde_json::json!({"kind":"invocation_preset","preset_id":request.preset_id,
                        "preset_revision":request.preset_revision,"preset_content_hash":request.preset_content_hash});
                    if serde_json::from_str::<serde_json::Value>(&definition.definition_json)
                        .ok()
                        .as_ref()
                        != Some(&expected)
                        || hex::encode(<sha2::Sha256 as sha2::Digest>::digest(
                            definition.definition_json.as_bytes(),
                        )) != definition.definition_hash
                    {
                        return serde_json::json!({"saved":false,"error_code":"schedule_definition_mismatch"});
                    }
                }
                let previous = match evohime_local_storage::automation_store::get_schedule(
                    database.connection(),
                    &request.schedule_id,
                ) {
                    Ok(value) => value,
                    Err(_) => {
                        return serde_json::json!({"saved":false,"error_code":"schedule_storage_unavailable"})
                    }
                };
                let record = evohime_local_storage::automation_store::AutomationScheduleRecord {
                    schedule_id: request.schedule_id.clone(),
                    definition_id: request.definition_id.clone(),
                    revision: request.revision,
                    owner_scope: request.owner_scope.clone(),
                    hour: request.hour as u8,
                    minute: request.minute as u8,
                    timezone_minutes: request.timezone_minutes,
                    missed_grace_ms: request.missed_grace_ms,
                    enabled: request.enabled,
                    last_slot: previous.and_then(|previous| {
                        (previous.definition_id == request.definition_id
                            && previous.revision == request.revision
                            && previous.owner_scope == request.owner_scope
                            && previous.workspace_path == request.workspace_path
                            && previous.preset_id.as_deref()
                                == (!request.preset_id.is_empty())
                                    .then_some(request.preset_id.as_str())
                            && previous.preset_revision
                                == (!request.preset_id.is_empty())
                                    .then_some(request.preset_revision)
                            && previous.preset_content_hash.as_deref()
                                == (!request.preset_content_hash.is_empty())
                                    .then_some(request.preset_content_hash.as_str()))
                        .then_some(previous.last_slot)
                        .flatten()
                    }),
                    preset_id: (!request.preset_id.is_empty()).then_some(request.preset_id.clone()),
                    preset_revision: (!request.preset_id.is_empty())
                        .then_some(request.preset_revision),
                    preset_content_hash: (!request.preset_content_hash.is_empty())
                        .then_some(request.preset_content_hash.clone()),
                    workspace_path: request.workspace_path.clone(),
                };
                let result = if record.preset_id.is_some() {
                    evohime_local_storage::automation_store::upsert_invocation_preset_schedule(
                        database.connection_mut(),
                        &record,
                        chat_mode,
                        now_ms(),
                    )
                } else if chat_mode.is_some() {
                    return serde_json::json!({"saved":false,"error_code":"schedule_chat_policy_unavailable"});
                } else {
                    evohime_local_storage::automation_store::upsert_schedule(
                        database.connection(),
                        &record,
                        now_ms(),
                    )
                };
                match result {
                    Ok(saved) => serde_json::json!({
                        "saved": saved,
                        "schedule_id": record.schedule_id,
                        "error_code": if saved { "" } else { "schedule_conflict" },
                    }),
                    Err(error) => serde_json::json!({
                        "saved": false,
                        "error_code": error.to_string(),
                    }),
                }
            }
        }
    }

    pub(crate) async fn dispatch_trigger_automation(
        &self,
        request: generated::TriggerAutomation,
    ) -> serde_json::Value {
        if request.definition_id.is_empty()
            || request.owner_scope.is_empty()
            || request.trigger_key.is_empty()
            || request.correlation_id.is_empty()
            || request.idempotency_key.is_empty()
            || request.revision == 0
            || request.input_json.len() > crate::automation::MAX_INPUT_BYTES
            || serde_json::from_str::<serde_json::Value>(&request.input_json).is_err()
        {
            return serde_json::json!({ "accepted": false, "run_id": "", "error_code": "invalid_trigger" });
        }
        let mut database = self.journal.database().lock().await;
        let Some(definition) = evohime_local_storage::automation_store::get_definition(
            database.connection(),
            &request.definition_id,
            request.revision,
            &request.owner_scope,
        )
        .ok()
        .flatten() else {
            return serde_json::json!({ "accepted": false, "run_id": "", "error_code": "unknown_definition" });
        };
        let payload_hash = hex::encode(<sha2::Sha256 as sha2::Digest>::digest(
            request.input_json.as_bytes(),
        ));
        let run = evohime_local_storage::automation_store::AutomationRunRecord {
            run_id: uuid::Uuid::new_v4().to_string(),
            definition_id: request.definition_id,
            revision: request.revision,
            owner_scope: request.owner_scope,
            idempotency_key: request.idempotency_key,
            payload_hash,
            state: "admitted".into(),
            generation: 1,
            permission_snapshot: "manual".into(),
            approval_snapshot: "manual".into(),
        };
        let now = now_ms();
        match evohime_local_storage::automation_store::admit_run(database.connection(), &run, now) {
            Ok(evohime_local_storage::automation_store::AdmitRunResult::Existing(existing)) => {
                serde_json::json!({ "accepted": true, "run_id": existing.run_id, "state": existing.state, "deduplicated": true, "error_code": "" })
            }
            Ok(evohime_local_storage::automation_store::AdmitRunResult::IdempotencyConflict {
                ..
            }) => {
                serde_json::json!({ "accepted": false, "run_id": "", "deduplicated": false, "error_code": "idempotency_conflict" })
            }
            Ok(evohime_local_storage::automation_store::AdmitRunResult::Inserted) => {
                let payload = serde_json::json!({
                    "definition_hash": definition.definition_hash,
                    "trigger": request.trigger_key,
                    "correlation_id": request.correlation_id,
                });
                let queued = evohime_local_storage::automation_store::transition_run(
                    database.connection_mut(),
                    evohime_local_storage::automation_store::RunTransition {
                        run_id: &run.run_id,
                        from_state: "admitted",
                        to_state: "queued",
                        generation: 1,
                        event_type: "manual_trigger",
                        payload_json: &payload.to_string(),
                        now_ms: now,
                    },
                )
                .unwrap_or(false);
                serde_json::json!({ "accepted": queued, "run_id": run.run_id, "state": if queued { "queued" } else { "admitted" }, "deduplicated": false, "error_code": if queued { "" } else { "transition_failed" } })
            }
            Err(error) => {
                serde_json::json!({ "accepted": false, "run_id": "", "error_code": error.to_string() })
            }
        }
    }

    pub(crate) async fn dispatch_list_automation_runs(
        &self,
        request: generated::ListAutomationRuns,
    ) -> serde_json::Value {
        if request.owner_scope.is_empty() {
            return serde_json::json!({ "runs": [], "error_code": "invalid_owner_scope" });
        }
        let database = self.journal.database().lock().await;
        match evohime_local_storage::automation_store::list_runs(
            database.connection(),
            &request.owner_scope,
            &request.definition_id,
            request.limit.clamp(1, 256),
        ) {
            Ok(runs) => serde_json::json!({ "runs": runs.into_iter().map(|run| serde_json::json!({
                "run_id": run.run_id, "definition_id": run.definition_id, "revision": run.revision,
                "owner_scope": run.owner_scope, "idempotency_key": run.idempotency_key,
                "state": run.state, "generation": run.generation,
            })).collect::<Vec<_>>(), "error_code": "" }),
            Err(error) => serde_json::json!({ "runs": [], "error_code": error.to_string() }),
        }
    }

    pub(crate) async fn dispatch_get_automation_run(
        &self,
        request: generated::GetAutomationRun,
    ) -> serde_json::Value {
        let database = self.journal.database().lock().await;
        match evohime_local_storage::automation_store::get_run(
            database.connection(),
            &request.run_id,
        ) {
            Ok(Some(run)) => serde_json::json!({
                "run_id": run.run_id, "definition_id": run.definition_id, "revision": run.revision,
                "owner_scope": run.owner_scope, "state": run.state, "generation": run.generation,
                "error_code": "",
            }),
            Ok(None) => {
                serde_json::json!({ "run_id": request.run_id, "state": "unknown_state", "error_code": "unknown_run" })
            }
            Err(error) => {
                serde_json::json!({ "run_id": request.run_id, "state": "unknown_state", "error_code": error.to_string() })
            }
        }
    }

    pub(crate) async fn dispatch_list_automation_events(
        &self,
        request: generated::ListAutomationEvents,
    ) -> serde_json::Value {
        let database = self.journal.database().lock().await;
        match evohime_local_storage::automation_store::list_run_events(
            database.connection(),
            &request.run_id,
            request.after_sequence,
            request.limit.clamp(1, 256) as u32,
        ) {
            Ok(events) => {
                serde_json::json!({ "run_id": request.run_id, "events": events.into_iter().map(|event| serde_json::json!({
                "sequence": event.run_sequence, "event_type": event.event_type, "generation": event.generation,
                "payload": event.payload_json, "created_at_ms": event.created_at_ms,
            })).collect::<Vec<_>>(), "error_code": "" })
            }
            Err(error) => {
                serde_json::json!({ "run_id": request.run_id, "events": [], "error_code": error.to_string() })
            }
        }
    }

    pub(crate) async fn dispatch_cancel_automation_run(
        &self,
        request: generated::CancelAutomationRun,
    ) -> serde_json::Value {
        let mut database = self.journal.database().lock().await;
        let cancelled = evohime_local_storage::automation_store::cancel_run(
            database.connection_mut(),
            &request.run_id,
            now_ms(),
        )
        .unwrap_or(false);
        serde_json::json!({ "run_id": request.run_id, "cancelled": cancelled, "error_code": if cancelled { "" } else { "not_cancellable" } })
    }

    pub(crate) async fn dispatch_set_automation_schedule_enabled(
        &self,
        request: generated::SetAutomationScheduleEnabled,
    ) -> serde_json::Value {
        let database = self.journal.database().lock().await;
        let enabled = evohime_local_storage::automation_store::set_schedule_enabled(
            database.connection(),
            &request.schedule_id,
            request.enabled,
            now_ms(),
        )
        .unwrap_or(false);
        serde_json::json!({ "schedule_id": request.schedule_id, "enabled": request.enabled, "updated": enabled, "error_code": if enabled { "" } else { "unknown_schedule" } })
    }

    pub(crate) async fn dispatch_delete_automation_schedule(
        &self,
        request: generated::DeleteAutomationSchedule,
    ) -> serde_json::Value {
        if request.schedule_id.is_empty()
            || request.schedule_id.len() > crate::automation::MAX_ID_BYTES
        {
            return serde_json::json!({ "deleted": false, "error_code": "invalid_schedule_id" });
        }
        let database = self.journal.database().lock().await;
        let deleted = evohime_local_storage::automation_store::delete_schedule(
            database.connection(),
            &request.schedule_id,
        )
        .unwrap_or(false);
        serde_json::json!({ "schedule_id": request.schedule_id, "deleted": deleted, "error_code": if deleted { "" } else { "unknown_schedule" } })
    }

    /// Polls every enabled schedule once. The compare-and-swap cursor is
    /// advanced before a trigger is admitted, so a second Core generation
    /// cannot publish the same wall-clock slot. The normal automation runtime
    /// consumes the durable admitted run; this method never executes effects.
    pub async fn poll_automation_schedules(&self) {
        let now = now_ms();
        let schedules = {
            let mut database = self.journal.database().lock().await;
            if evohime_local_storage::automation_store::reconcile_scheduled_workflow_terminals(
                database.connection_mut(),
            )
            .is_err()
            {
                tracing::warn!("scheduled workflow terminal projection unavailable");
            }
            evohime_local_storage::automation_store::list_enabled_schedules(database.connection())
                .unwrap_or_default()
        };
        for schedule in schedules {
            let decision = self
                .invoke_required_service(
                    "workflow.schedule_decide",
                    serde_json::json!({
                        "hour": schedule.hour,
                        "minute": schedule.minute,
                        "timezone_minutes": schedule.timezone_minutes,
                        "missed_grace_ms": schedule.missed_grace_ms,
                        "definition_id": schedule.definition_id,
                        "revision": schedule.revision,
                        "last_slot": schedule.last_slot,
                        "now_ms": now,
                    }),
                )
                .await;
            let Ok(decision) = decision else { continue };
            let decision_kind = decision.get("decision").and_then(serde_json::Value::as_str);
            if decision_kind == Some("not_due") {
                continue;
            }
            let Some(slot) = decision.get("slot").and_then(serde_json::Value::as_str) else {
                continue;
            };
            let Some(idempotency_key) = decision
                .get("idempotency_key")
                .and_then(serde_json::Value::as_str)
            else {
                continue;
            };
            let missed = match decision_kind {
                Some("trigger") => false,
                Some("missed") => true,
                _ => continue,
            };
            let slot = slot.to_owned();
            let idempotency_key = idempotency_key.to_owned();
            let mut database = self.journal.database().lock().await;
            let Some(definition) = evohime_local_storage::automation_store::get_definition(
                database.connection(),
                &schedule.definition_id,
                schedule.revision,
                &schedule.owner_scope,
            )
            .ok()
            .flatten() else {
                // Не сдвигаем cursor: после восстановления definition следующий
                // poll должен повторить попытку, а не потерять слот.
                continue;
            };
            let chat_mode =
                match evohime_local_storage::automation_store::claim_schedule_slot_with_chat_mode(
                    database.connection_mut(),
                    &schedule,
                    &slot,
                    now,
                ) {
                    Ok(Some(mode)) => mode,
                    Ok(None) => continue,
                    Err(_) => {
                        tracing::warn!("schedule claim or chat policy unavailable");
                        continue;
                    }
                };
            if missed {
                let payload = serde_json::json!({
                    "schedule_id": schedule.schedule_id,
                    "definition_id": schedule.definition_id,
                    "revision": schedule.revision,
                    "slot": slot,
                    "idempotency_key": idempotency_key,
                    "reason": "missed_tick",
                });
                let _ = database.append_event(
                    &schedule.schedule_id,
                    "automation.schedule_missed",
                    &serde_json::to_vec(&payload).unwrap_or_default(),
                );
                continue;
            }
            if let (Some(preset_id), Some(preset_revision), Some(preset_hash)) = (
                schedule.preset_id.clone(),
                schedule.preset_revision,
                schedule.preset_content_hash.clone(),
            ) {
                let preset = evohime_local_storage::invocation_presets_store::read_revision(
                    database.connection(),
                    &schedule.owner_scope,
                    &preset_id,
                    preset_revision,
                )
                .ok()
                .flatten()
                .and_then(|(content, stored_hash, state)| {
                    if stored_hash != preset_hash || state != "ready" {
                        return None;
                    }
                    serde_json::from_str::<crate::invocation_presets::InvocationPreset>(&content)
                        .ok()
                        .filter(|preset| {
                            preset.owner_scope == schedule.owner_scope
                                && preset.id == preset_id
                                && preset.content_hash == preset_hash
                                && preset.revision == preset_revision
                                && preset.canonical_content_hash().ok().as_deref()
                                    == Some(preset_hash.as_str())
                        })
                });
                let workspace_path = schedule.workspace_path.clone();
                let schedule_id = schedule.schedule_id.clone();
                let idempotency_key = idempotency_key.clone();
                drop(database);
                match preset {
                    Some(preset) => {
                        let result = self
                            .start_invocation_preset(
                                preset,
                                workspace_path,
                                idempotency_key,
                                Some(ScheduledPresetContext {
                                    schedule_id: schedule_id.clone(),
                                    preset_id: preset_id.clone(),
                                    preset_revision,
                                    definition_id: schedule.definition_id.clone(),
                                    definition_revision: schedule.revision,
                                    owner_scope: schedule.owner_scope.clone(),
                                    preset_content_hash: preset_hash.clone(),
                                    slot: slot.clone(),
                                    chat_mode,
                                }),
                            )
                            .await;
                        if result.is_err() {
                            let database = self.journal.database().lock().await;
                            let payload = serde_json::json!({"schedule_id":schedule_id,"preset_id":preset_id,"revision":preset_revision,"outcome":"blocked","error_code":result.err().unwrap_or_default()});
                            let _ = database.append_event(
                                &schedule_id,
                                "automation.preset_blocked",
                                &serde_json::to_vec(&payload).unwrap_or_default(),
                            );
                        }
                    }
                    None => {
                        let database = self.journal.database().lock().await;
                        let payload = serde_json::json!({"schedule_id":schedule_id,"preset_id":preset_id,"revision":preset_revision,"outcome":"blocked","error_code":"preset_drift_or_rebinding"});
                        let _ = database.append_event(
                            &schedule_id,
                            "automation.preset_blocked",
                            &serde_json::to_vec(&payload).unwrap_or_default(),
                        );
                    }
                }
                continue;
            }
            let input_json = "{}".to_string();
            let payload_hash = hex::encode(<sha2::Sha256 as sha2::Digest>::digest(
                input_json.as_bytes(),
            ));
            let run = evohime_local_storage::automation_store::AutomationRunRecord {
                run_id: uuid::Uuid::new_v4().to_string(),
                definition_id: schedule.definition_id.clone(),
                revision: schedule.revision,
                owner_scope: schedule.owner_scope.clone(),
                idempotency_key,
                payload_hash,
                state: "admitted".into(),
                generation: 1,
                permission_snapshot: "scheduler".into(),
                approval_snapshot: "scheduler".into(),
            };
            if let Ok(evohime_local_storage::automation_store::AdmitRunResult::Inserted) =
                evohime_local_storage::automation_store::admit_run(database.connection(), &run, now)
            {
                let payload = serde_json::json!({
                    "schedule_id": schedule.schedule_id,
                    "slot": slot,
                    "definition_hash": definition.definition_hash,
                    "trigger": "timer",
                });
                let _ = evohime_local_storage::automation_store::transition_run(
                    database.connection_mut(),
                    evohime_local_storage::automation_store::RunTransition {
                        run_id: &run.run_id,
                        from_state: "admitted",
                        to_state: "queued",
                        generation: 1,
                        event_type: "scheduled",
                        payload_json: &payload.to_string(),
                        now_ms: now,
                    },
                );
            }
        }
    }
}

#[cfg(test)]
mod scheduled_chat_mode_tests {
    use evohime_local_storage::{automation_store as schedules, workflow_store as workflows};

    #[tokio::test]
    async fn terminal_scheduled_workflow_replays_after_reopen_only_once() {
        let directory = tempfile::tempdir().expect("temporary journal directory");
        let path = directory.path().join("scheduled-replay.db");
        let workspace = "C:/work/repo";
        let schedule = schedules::AutomationScheduleRecord {
            schedule_id: "schedule-a".into(),
            definition_id: "definition-a".into(),
            revision: 1,
            owner_scope: workspace.into(),
            hour: 9,
            minute: 0,
            timezone_minutes: 0,
            missed_grace_ms: 60_000,
            enabled: true,
            last_slot: None,
            preset_id: Some("preset-a".into()),
            preset_revision: Some(1),
            preset_content_hash: Some("hash".into()),
            workspace_path: workspace.into(),
        };
        let link = schedules::ScheduledWorkflowLink {
            run_id: "run-a".into(),
            schedule_id: schedule.schedule_id.clone(),
            owner_scope: workspace.into(),
            definition_id: schedule.definition_id.clone(),
            definition_revision: 1,
            preset_id: "preset-a".into(),
            preset_revision: 1,
            preset_content_hash: "hash".into(),
            slot: "slot-a".into(),
            workspace_path: workspace.into(),
            chat_mode: "shared".into(),
            prompt: "actual start label".into(),
        };
        {
            let journal = crate::core_journal::EventJournal::open(&path).unwrap();
            {
                let mut database = journal.database.lock().await;
                schedules::insert_definition(
                    database.connection(),
                    &schedules::AutomationDefinitionRecord {
                        definition_id: schedule.definition_id.clone(),
                        revision: 1,
                        owner_scope: workspace.into(),
                        definition_json: "{}".into(),
                        definition_hash: "hash".into(),
                    },
                    1,
                )
                .unwrap();
                assert!(schedules::upsert_invocation_preset_schedule(
                    database.connection_mut(),
                    &schedule,
                    Some("shared"),
                    2
                )
                .unwrap());
                assert_eq!(
                    schedules::claim_schedule_slot_with_chat_mode(
                        database.connection_mut(),
                        &schedule,
                        "slot-a",
                        3
                    )
                    .unwrap()
                    .as_deref(),
                    Some("shared")
                );
            }
            let run = workflows::WorkflowRunRecord {
                run_id: "run-a".into(),
                task_id: "run-a".into(),
                template_id: "template-a".into(),
                template_version: 1,
                graph_id: "graph-a".into(),
                graph_version: 1,
                graph_hash: "hash".into(),
                graph_json: "{}".into(),
                inputs_json: "{}".into(),
                policy_json: serde_json::json!({"workspace_path":workspace}).to_string(),
                state: workflows::RunState::Pending,
                created_at_ms: 3,
                updated_at_ms: 3,
                terminal_reason: String::new(),
                cancel_requested: false,
                lease_owner: String::new(),
                lease_expires_at_ms: 0,
            };
            let mut foreign = link.clone();
            foreign.workspace_path = "C:/other".into();
            assert!(journal
                .insert_scheduled_workflow_run(&run, &[], &foreign)
                .await
                .is_err());
            assert!(journal.workflow_run("run-a").await.unwrap().is_none());
            journal
                .insert_scheduled_workflow_run(&run, &[], &link)
                .await
                .unwrap();
            let mut database = journal.database.lock().await;
            workflows::update_run_state(
                database.connection(),
                "run-a",
                workflows::RunState::WaitingApproval,
                "",
                4,
            )
            .unwrap();
            assert_eq!(
                schedules::reconcile_scheduled_workflow_terminals(database.connection_mut())
                    .unwrap(),
                0
            );
            workflows::update_run_state(
                database.connection(),
                "run-a",
                workflows::RunState::Failed,
                "fixture_failure",
                5,
            )
            .unwrap();
            // Deliberately leave terminal projection unmaterialized until restart.
        }
        let reopened = crate::core_journal::EventJournal::open(&path).unwrap();
        {
            let mut database = reopened.database.lock().await;
            assert_eq!(
                schedules::reconcile_scheduled_workflow_terminals(database.connection_mut())
                    .unwrap(),
                1
            );
            assert_eq!(
                schedules::reconcile_scheduled_workflow_terminals(database.connection_mut())
                    .unwrap(),
                0
            );
        }
        let replay = reopened.replay_bounded(0, 64).await.unwrap();
        let events: Vec<_> = replay
            .events
            .iter()
            .filter(|event| {
                matches!(
                    event.event_type.as_str(),
                    "automation.run_started" | "automation.run_finished"
                )
            })
            .collect();
        assert_eq!(events.len(), 2);
        assert_eq!(events[0].event_type, "automation.run_started");
        assert_eq!(events[1].event_type, "automation.run_finished");
        assert_eq!(events[0].task_id, "run-a");
        assert_eq!(events[1].task_id, "run-a");
        let restored: serde_json::Value = serde_json::from_slice(&events[1].payload).unwrap();
        assert_eq!(restored["owner_scope"], workspace);
        assert_eq!(restored["workspace_path"], workspace);
        assert_eq!(restored["run_id"], "run-a");
        assert_eq!(restored["chat_mode"], "shared");
        assert_eq!(restored["prompt"], "actual start label");
        assert_eq!(restored["workflow_state"], "failed");
        assert_eq!(restored["outcome"], "failed");
        assert_eq!(restored["error_code"], "workflow_failed");
    }
}
