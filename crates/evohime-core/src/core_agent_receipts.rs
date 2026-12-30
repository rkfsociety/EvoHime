use super::*;

fn benchmark_ledger_event(
    context: &ToolContext,
    request: &ReceiptActionRequest,
    scope: &crate::core_agent::BenchmarkAttemptScope,
    state_after: evohime_local_storage::execution_ledger::ActionState,
    body: evohime_local_storage::execution_ledger::ExecutionEventBody,
) -> evohime_local_storage::execution_ledger::ExecutionEventV1 {
    use evohime_local_storage::execution_ledger::{ExecutionEventV1, RedactionMeta, RunScope};

    ExecutionEventV1 {
        schema_version: 1,
        event_id: Uuid::now_v7().to_string(),
        sequence_id: None,
        run_scope: RunScope::BenchmarkAttempt,
        run_id: scope.run_id.clone(),
        session_id: Some(
            context
                .session_id
                .map(|id| id.to_string())
                .unwrap_or_else(|| request.task_id.clone()),
        ),
        task_id: request.task_id.clone(),
        created_at_ms: task_memory::now_millis() as i64,
        state_after: Some(state_after),
        action_id: Some(request.action_id.to_string()),
        tool_call_id: None,
        observation_id: None,
        receipt_id: None,
        failure_id: None,
        workflow_run_id: None,
        node_id: None,
        attempt_id: Some(scope.attempt_id.clone()),
        effect_id: None,
        model_request_id: None,
        body,
        redaction: RedactionMeta {
            secrets_present: crate::audit::sensitive_tool_input(&request.input)
                || crate::audit::contains_secret(&request.preview),
            digest: None,
        },
    }
}

impl ToolAgent {
    pub(super) async fn receipt_prepare_approval(
        &self,
        approval: ReceiptApprovalInput<'_>,
    ) -> Result<(), String> {
        let (Some(journal), Some(keys)) = (&self.journal, &self.receipt_keys) else {
            return Ok(());
        };
        let action_id = Uuid::now_v7();
        let request = ReceiptActionRequest {
            action_id,
            task_id: approval.task_id.to_owned(),
            run_id: approval.task_id.to_owned(),
            tool_name: approval.tool.to_owned(),
            policy_id: format!("permission:{}", approval.permission),
            normalized_scope: approval.scope.to_owned(),
            input: approval.input.clone(),
            policy_decision: ReceiptPolicyDecision::ApprovalRequired,
            approval_id: Some(approval.approval_id),
            parent_approval_ref: None,
            preview: serde_json::to_string(approval.preview)
                .map_err(|error| format!("approval preview serialization failed: {error}"))?,
        };
        let capability = Self::capability_snapshot_for_action(
            action_id,
            approval.task_id,
            approval.tool,
            approval.scope,
        )?;
        let mut database = journal.database().lock().await;
        let signer = CoreReceiptSigner(Arc::clone(keys));
        let mut runtime = ReceiptRuntime::new(database.connection_mut(), &signer)
            .map_err(|error| error.to_string())?;
        let prepared = match runtime.prepare_existing_approval(request.clone()) {
            Ok(value) => value,
            Err(error) => {
                let code = error.to_string();
                let marker = if code.contains("signer_unavailable") {
                    "signer_unavailable"
                } else if code.contains("storage_key_unavailable") {
                    "storage_key_unavailable"
                } else {
                    "signer_unavailable"
                };
                let _ = runtime.store_unsigned_runtime_marker(request.action_id, marker);
                return Err(code);
            }
        };
        evohime_receipts::runtime::bind_capability_to_action(
            database.connection(),
            action_id,
            &capability,
            1,
        )
        .map_err(|e| e.to_string())?;
        let decision = evohime_receipts::capability::PolicyDecision::new(
            evohime_receipts::capability::PolicyOutcome::ApprovalRequired,
            "approval_required",
        )
        .map_err(|e| e.to_string())?;
        evohime_receipts::runtime::persist_policy_decision(
            database.connection(),
            action_id,
            Some(&capability.snapshot_hash),
            &decision,
        )
        .map_err(|e| e.to_string())?;
        match prepared {
            ReceiptPrepareOutcome::ApprovalRequired { .. } => Ok(()),
            _ => Err("receipt.approval_required".to_owned()),
        }
    }

    pub(super) async fn receipt_prepare_allowed(
        &self,
        task_id: &str,
        tool: &str,
        scope: &str,
        input: &serde_json::Value,
        preview: &evohime_permissions::ApprovalPreview,
    ) -> Result<Option<ReceiptActionRequest>, String> {
        let (Some(journal), Some(keys)) = (&self.journal, &self.receipt_keys) else {
            return Ok(None);
        };
        let request = ReceiptActionRequest {
            action_id: Uuid::now_v7(),
            task_id: task_id.to_owned(),
            run_id: task_id.to_owned(),
            tool_name: tool.to_owned(),
            policy_id: PERMISSION_POLICY_ID.into(),
            normalized_scope: scope.to_owned(),
            input: input.clone(),
            policy_decision: ReceiptPolicyDecision::Allow,
            approval_id: None,
            parent_approval_ref: None,
            preview: serde_json::to_string(preview)
                .map_err(|error| format!("read preview serialization failed: {error}"))?,
        };
        let capability =
            Self::capability_snapshot_for_action(request.action_id, task_id, tool, scope)?;
        let mut database = journal.database().lock().await;
        let signer = CoreReceiptSigner(Arc::clone(keys));
        let mut runtime =
            ReceiptRuntime::new(database.connection_mut(), &signer).map_err(|e| e.to_string())?;
        let prepared = match runtime.prepare(request.clone()) {
            Ok(value) => value,
            Err(error) => {
                let code = error.to_string();
                let marker = if code.contains("signer_unavailable") {
                    "signer_unavailable"
                } else if code.contains("storage_key_unavailable") {
                    "storage_key_unavailable"
                } else {
                    "signer_unavailable"
                };
                let _ = runtime.store_unsigned_runtime_marker(request.action_id, marker);
                return Err(code);
            }
        };
        if !matches!(prepared, ReceiptPrepareOutcome::Prepared { .. }) {
            return Err("receipt.precondition_failed".into());
        }
        evohime_receipts::runtime::bind_capability_to_action(
            database.connection(),
            request.action_id,
            &capability,
            1,
        )
        .map_err(|e| e.to_string())?;
        let decision = evohime_receipts::capability::PolicyDecision::new(
            evohime_receipts::capability::PolicyOutcome::Allowed,
            "preflight_allowed",
        )
        .map_err(|e| e.to_string())?;
        evohime_receipts::runtime::persist_policy_decision(
            database.connection(),
            request.action_id,
            Some(&capability.snapshot_hash),
            &decision,
        )
        .map_err(|e| e.to_string())?;
        let runtime =
            ReceiptRuntime::new(database.connection_mut(), &signer).map_err(|e| e.to_string())?;
        runtime
            .mark_started(request.action_id)
            .map_err(|e| e.to_string())?;
        Ok(Some(request))
    }

    pub(super) async fn receipt_claim_approval(
        &self,
        approval: ReceiptClaimInput<'_>,
    ) -> Result<(Uuid, ReceiptActionRequest), String> {
        let (Some(journal), Some(keys)) = (&self.journal, &self.receipt_keys) else {
            return Ok((
                Uuid::nil(),
                ReceiptActionRequest {
                    action_id: Uuid::nil(),
                    task_id: approval.task_id.to_owned(),
                    run_id: approval.task_id.to_owned(),
                    tool_name: approval.tool.to_owned(),
                    policy_id: approval.permission.to_owned(),
                    normalized_scope: approval.scope.to_owned(),
                    input: approval.input.clone(),
                    policy_decision: ReceiptPolicyDecision::ApprovalRequired,
                    approval_id: Some(approval.approval_id),
                    parent_approval_ref: None,
                    preview: String::new(),
                },
            ));
        };
        let action_id = {
            let database = journal.database().lock().await;
            database
                .connection()
                .query_row(
                    "SELECT action_id FROM receipt_approval_intents WHERE approval_id=?1",
                    [approval.approval_id.to_string()],
                    |row| row.get::<_, String>(0),
                )
                .map_err(|error| error.to_string())?
                .parse::<Uuid>()
                .map_err(|_| "receipt.schema_violation".to_owned())?
        };
        let request = ReceiptActionRequest {
            action_id,
            task_id: approval.task_id.to_owned(),
            run_id: approval.task_id.to_owned(),
            tool_name: approval.tool.to_owned(),
            policy_id: format!("permission:{}", approval.permission),
            normalized_scope: approval.scope.to_owned(),
            input: approval.input.clone(),
            policy_decision: ReceiptPolicyDecision::ApprovalRequired,
            approval_id: Some(approval.approval_id),
            parent_approval_ref: None,
            preview: serde_json::to_string(approval.preview)
                .map_err(|error| format!("approval preview serialization failed: {error}"))?,
        };
        let capability = Self::capability_snapshot_for_action(
            action_id,
            approval.task_id,
            approval.tool,
            approval.scope,
        )?;
        // Execution-gate policy recheck: a stale approval never bypasses a
        // policy that changed after Prepare. This is a global-mode recheck
        // (scope-specific rechecks are covered separately by the exact
        // call-hash comparison inside claim_approval_checked).
        let policy_ok = matches!(
            self.tools
                .permissions()
                .check(approval.permission_value)
                .await,
            evohime_permissions::PermissionDecision::Allowed
                | evohime_permissions::PermissionDecision::NeedsApproval
        );
        let mut database = journal.database().lock().await;
        let signer = CoreReceiptSigner(Arc::clone(keys));
        let mut runtime =
            ReceiptRuntime::new(database.connection_mut(), &signer).map_err(|e| e.to_string())?;
        runtime
            .grant_approval(approval.approval_id)
            .map_err(|e| e.to_string())?;
        runtime
            .claim_approval_checked_with_binding(
                &request,
                approval.approval_id,
                &capability.session_id,
                &capability.snapshot_hash,
                capability.policy_version,
                |_| policy_ok,
            )
            .map_err(|e| e.to_string())?;
        Ok((action_id, request))
    }

    pub(super) async fn receipt_refuse_approval(&self, refusal: ReceiptRefuseInput<'_>) {
        let (Some(journal), Some(keys)) = (&self.journal, &self.receipt_keys) else {
            return;
        };
        let mut database = journal.database().lock().await;
        let action_id: Result<String, _> = database.connection().query_row(
            "SELECT action_id FROM receipt_approval_intents WHERE approval_id=?1",
            [refusal.approval_id.to_string()],
            |row| row.get(0),
        );
        let Ok(action_id) = action_id else {
            return;
        };
        let Ok(action_id) = action_id.parse::<Uuid>() else {
            return;
        };
        let request = ReceiptActionRequest {
            action_id,
            task_id: refusal.task_id.to_owned(),
            run_id: refusal.task_id.to_owned(),
            tool_name: refusal.tool.to_owned(),
            policy_id: format!("permission:{}", refusal.permission),
            normalized_scope: refusal.scope.to_owned(),
            input: refusal.input.clone(),
            policy_decision: ReceiptPolicyDecision::ApprovalRequired,
            approval_id: Some(refusal.approval_id),
            parent_approval_ref: None,
            preview: match serde_json::to_string(refusal.preview) {
                Ok(preview) => preview,
                Err(error) => {
                    tracing::warn!(%error, "approval preview serialization failed during refusal");
                    "approval".to_owned()
                }
            },
        };
        let signer = CoreReceiptSigner(Arc::clone(keys));
        let Ok(mut runtime) = ReceiptRuntime::new(database.connection_mut(), &signer) else {
            return;
        };
        let _ = runtime.refuse(&request, refusal.code);
    }

    // Preserve explicit dispatch context, call origin, cancellation and pending image handoff.
    #[allow(clippy::too_many_arguments)]
    pub(super) async fn execute_tool_with_receipt(
        &self,
        context: &ToolContext,
        local_assistant_task_id: Option<&str>,
        call_origin: (
            &str,
            Option<&evohime_local_storage::domains::receipts::ToolIntentRecord>,
        ),
        name: &str,
        input: serde_json::Value,
        cancellation: CancellationToken,
        pending_image: &mut Option<evohime_model_gateway::providers::ChatImage>,
    ) -> Result<evohime_tool_runtime::ToolResult, evohime_tool_runtime::ToolError> {
        if self.scenario_simulation.is_some() {
            return Err(evohime_tool_runtime::ToolError::Execution(
                "scenario_live_dispatch".into(),
            ));
        }
        let (tool_call_id, intent) = call_origin;
        let preflight = match self.tools.preflight(context, name, &input).await {
            Ok(preflight) => preflight,
            Err(error) => {
                if self.benchmark_attempt.is_some() {
                    self.record_benchmark_dispatch_rejection(context, tool_call_id, &input)
                        .await?;
                }
                return Err(error);
            }
        };
        match preflight {
            evohime_tool_runtime::ToolPreflightDecision::Denied(permission) => {
                if let (Some(journal), Some(keys)) = (&self.journal, &self.receipt_keys) {
                    let request = ReceiptActionRequest {
                        action_id: Uuid::now_v7(),
                        task_id: context.task_id.to_string(),
                        run_id: context.task_id.to_string(),
                        tool_name: name.to_owned(),
                        policy_id: PERMISSION_POLICY_ID.into(),
                        normalized_scope: String::new(),
                        input: input.clone(),
                        policy_decision: ReceiptPolicyDecision::Deny,
                        approval_id: None,
                        parent_approval_ref: None,
                        preview: String::new(),
                    };
                    let mut database = journal.database().lock().await;
                    let signer = CoreReceiptSigner(Arc::clone(keys));
                    if let Ok(mut runtime) = ReceiptRuntime::new(database.connection_mut(), &signer)
                    {
                        if runtime.prepare(request.clone()).is_err() {
                            let _ = runtime.store_unsigned_runtime_marker(
                                request.action_id,
                                "signer_unavailable",
                            );
                        }
                    }
                }
                if self.benchmark_attempt.is_some() {
                    self.record_benchmark_dispatch_rejection(context, tool_call_id, &input)
                        .await?;
                }
                Err(evohime_tool_runtime::ToolError::PermissionDenied(
                    permission,
                ))
            }
            evohime_tool_runtime::ToolPreflightDecision::ApprovalRequired { .. } => {
                if self.benchmark_attempt.is_some() {
                    self.record_benchmark_dispatch_rejection(context, tool_call_id, &input)
                        .await?;
                    return Err(evohime_tool_runtime::ToolError::Execution(
                        "benchmark_approval_unavailable".into(),
                    ));
                }
                // A preflight approval request must never fall through to the
                // effect implementation. Re-entering the ordinary execute
                // path creates the approval intent and returns NeedsApproval.
                self.tools
                    .execute_with_cancellation(context, name, input, cancellation)
                    .await
            }
            evohime_tool_runtime::ToolPreflightDecision::Allowed { scope, preview } => {
                let scope = self
                    .tools
                    .permissions()
                    .normalize_scope(&scope)
                    .map_err(evohime_tool_runtime::ToolError::Execution)?;
                let read_only = matches!(
                    name,
                    TOOL_READ
                        | TOOL_LIST_DIR
                        | TOOL_GLOB
                        | TOOL_GREP
                        | "sqlite_inspect"
                        | "sqlite_schema"
                        | "sqlite_query"
                        | "archive_list"
                        | "archive_read"
                        | "file_stat"
                        | "git_status"
                        | "git_diff"
                        | "workspace.list"
                        | "workspace.read"
                        | "workspace.search"
                );
                if read_only && self.benchmark_attempt.is_none() {
                    let candidate_id = Uuid::now_v7();
                    if let Some((false, policy_version)) =
                        self.receipt_sampling_decision(candidate_id, name).await
                    {
                        let result = self
                            .execute_tool_effect(context, name, input.clone(), cancellation)
                            .await;
                        if result.is_ok() {
                            self.receipt_unsampled_marker(
                                candidate_id,
                                name,
                                &scope,
                                &input,
                                policy_version,
                            )
                            .await;
                            return result;
                        }
                        let request = self
                            .receipt_prepare_allowed(
                                &context.task_id.to_string(),
                                name,
                                &scope,
                                &input,
                                &preview,
                            )
                            .await
                            .map_err(evohime_tool_runtime::ToolError::Execution)?;
                        if let Some(request) = request {
                            let outcome = match &result {
                                Ok(value) => recovery::ToolOutcome::success(value.clone()),
                                Err(error) => recovery::ToolOutcome::from_error(
                                    evohime_tool_runtime::ToolError::Execution(error.to_string()),
                                ),
                            };
                            let _ = self.receipt_complete(&request, &outcome, intent).await;
                        }
                        return result;
                    }
                }
                let request = self
                    .receipt_prepare_allowed(
                        &context.task_id.to_string(),
                        name,
                        &scope,
                        &input,
                        &preview,
                    )
                    .await;
                let request = match request {
                    Ok(Some(request)) => Some(request),
                    Ok(None) if self.benchmark_attempt.is_some() => {
                        self.record_benchmark_dispatch_rejection(context, tool_call_id, &input)
                            .await?;
                        return Err(evohime_tool_runtime::ToolError::Execution(
                            "benchmark_receipt_unavailable".into(),
                        ));
                    }
                    Ok(None) => None,
                    Err(error) => {
                        if self.benchmark_attempt.is_some() {
                            self.record_benchmark_dispatch_rejection(context, tool_call_id, &input)
                                .await?;
                        }
                        return Err(evohime_tool_runtime::ToolError::Execution(error));
                    }
                };
                if self.benchmark_attempt.is_some() {
                    let Some(request) = request.as_ref() else {
                        return Err(evohime_tool_runtime::ToolError::Execution(
                            "benchmark_receipt_unavailable".into(),
                        ));
                    };
                    self.record_benchmark_tool_call(context, request).await?;
                }
                if let Some(journal) = &self.journal {
                    crate::file_effect_recovery::record_file_proof(
                        journal,
                        context,
                        tool_call_id,
                        name,
                        &input,
                    )
                    .await
                    .map_err(|error| {
                        evohime_tool_runtime::ToolError::Execution(error.to_string())
                    })?;
                }
                let result = if matches!(name, "app_control" | "app_snapshot") {
                    let id = request
                        .as_ref()
                        .map(|r| r.action_id)
                        .unwrap_or_else(Uuid::nil);
                    self.execute_tool_after_approval(
                        context,
                        local_assistant_task_id,
                        &scope,
                        name,
                        id,
                        tool_call_id,
                        pending_image,
                        input,
                        cancellation,
                    )
                    .await
                } else if local_assistant_task_id
                    .is_some_and(crate::local_assistant_read_only::is_task)
                    && matches!(name, "write" | "edit")
                {
                    let Some(request) = request.as_ref() else {
                        return Err(evohime_tool_runtime::ToolError::Execution(
                            "owner_effect_receipt_missing".into(),
                        ));
                    };
                    self.execute_owner_file_effect(
                        context,
                        local_assistant_task_id.unwrap_or_default(),
                        &scope,
                        tool_call_id,
                        request.action_id,
                        name,
                        input,
                        cancellation,
                    )
                    .await
                } else {
                    self.execute_tool_effect(context, name, input, cancellation)
                        .await
                };
                if let Some(request) = request {
                    if matches!(
                        &result,
                        Err(evohime_tool_runtime::ToolError::Execution(message))
                            if message.starts_with("owner_effect_pending_recovery:")
                    ) {
                        if let Err(error) = self.receipt_pending(&request, "unknown").await {
                            tracing::error!(action_id = %request.action_id, %error, "owner effect recovery receipt persistence failed");
                        }
                        return result;
                    }
                    if matches!(
                        &result,
                        Err(evohime_tool_runtime::ToolError::NeedsApproval(_))
                    ) {
                        if let Err(error) = self.receipt_pending(&request, "unknown").await {
                            tracing::error!(action_id = %request.action_id, %error, "receipt recovery marker persistence failed");
                        }
                        return Err(evohime_tool_runtime::ToolError::Execution(
                            "receipt.policy_changed".into(),
                        ));
                    }
                    let outcome = match &result {
                        Ok(value) => recovery::ToolOutcome::success(value.clone()),
                        Err(error) => recovery::ToolOutcome::from_error(
                            evohime_tool_runtime::ToolError::Execution(error.to_string()),
                        ),
                    };
                    let receipt_hash = self.receipt_complete(&request, &outcome, intent).await;
                    if self.benchmark_attempt.is_some() {
                        let Some(receipt_hash) = receipt_hash else {
                            return Err(evohime_tool_runtime::ToolError::Execution(
                                "benchmark_receipt_unavailable".into(),
                            ));
                        };
                        self.record_benchmark_tool_outcome(
                            context,
                            &request,
                            &outcome,
                            &receipt_hash,
                        )
                        .await?;
                    }
                }
                result
            }
        }
    }

    async fn record_benchmark_tool_call(
        &self,
        context: &ToolContext,
        request: &ReceiptActionRequest,
    ) -> Result<(), evohime_tool_runtime::ToolError> {
        let Some(scope) = self.benchmark_attempt.as_ref() else {
            return Ok(());
        };
        let journal = self.journal.as_ref().ok_or_else(|| {
            evohime_tool_runtime::ToolError::Execution("benchmark_trace_unavailable".into())
        })?;
        let tool_call_hash = evohime_receipts::runtime::canonical_call_hash(
            &request.tool_name,
            &request.normalized_scope,
            &request.input,
        )
        .map_err(|_| {
            evohime_tool_runtime::ToolError::Execution("benchmark_trace_invalid".into())
        })?;
        let event = benchmark_ledger_event(
            context,
            request,
            scope,
            evohime_local_storage::execution_ledger::ActionState::Running,
            evohime_local_storage::execution_ledger::ExecutionEventBody::ToolCall {
                tool_name: request.tool_name.clone(),
                tool_call_hash,
                manifest_hash: None,
            },
        );
        let database = journal.database().lock().await;
        database
            .append_ledger_event(&event)
            .map(|_| ())
            .map_err(|_| {
                evohime_tool_runtime::ToolError::Execution("benchmark_trace_publish_failed".into())
            })
    }

    async fn record_benchmark_tool_outcome(
        &self,
        context: &ToolContext,
        request: &ReceiptActionRequest,
        outcome: &recovery::ToolOutcome,
        receipt_hash: &str,
    ) -> Result<(), evohime_tool_runtime::ToolError> {
        let Some(scope) = self.benchmark_attempt.as_ref() else {
            return Ok(());
        };
        let journal = self.journal.as_ref().ok_or_else(|| {
            evohime_tool_runtime::ToolError::Execution("benchmark_trace_unavailable".into())
        })?;
        let mut events = Vec::with_capacity(2);
        if outcome.ok {
            let output_digest = outcome
                .structured
                .get("output_digest")
                .and_then(serde_json::Value::as_str)
                .map(str::to_owned)
                .unwrap_or_else(|| evohime_receipts::sha256_hex(outcome.output.as_bytes()));
            events.push(benchmark_ledger_event(
                context,
                request,
                scope,
                evohime_local_storage::execution_ledger::ActionState::Running,
                evohime_local_storage::execution_ledger::ExecutionEventBody::Observation {
                    summary_digest: output_digest,
                    artifact_refs: Vec::new(),
                },
            ));
            events.push(benchmark_ledger_event(
                context,
                request,
                scope,
                evohime_local_storage::execution_ledger::ActionState::Succeeded,
                evohime_local_storage::execution_ledger::ExecutionEventBody::ToolReceipt {
                    receipt_action_id: request.action_id.to_string(),
                    receipt_hash: receipt_hash.to_owned(),
                },
            ));
        } else {
            events.push(benchmark_ledger_event(
                context,
                request,
                scope,
                evohime_local_storage::execution_ledger::ActionState::Failed,
                evohime_local_storage::execution_ledger::ExecutionEventBody::TypedFailure {
                    error_class: "tool_failed".into(),
                    provider_error_id: None,
                },
            ));
        }
        let database = journal.database().lock().await;
        database
            .append_ledger_events(&events)
            .map(|_| ())
            .map_err(|_| {
                evohime_tool_runtime::ToolError::Execution("benchmark_trace_publish_failed".into())
            })
    }

    pub(super) async fn record_benchmark_dispatch_rejection(
        &self,
        context: &ToolContext,
        tool_call_id: &str,
        input: &serde_json::Value,
    ) -> Result<(), evohime_tool_runtime::ToolError> {
        let Some(scope) = self.benchmark_attempt.as_ref() else {
            return Ok(());
        };
        let journal = self.journal.as_ref().ok_or_else(|| {
            evohime_tool_runtime::ToolError::Execution("benchmark_trace_unavailable".into())
        })?;
        let event = evohime_local_storage::execution_ledger::ExecutionEventV1 {
            schema_version: 1,
            event_id: Uuid::now_v7().to_string(),
            sequence_id: None,
            run_scope: evohime_local_storage::execution_ledger::RunScope::BenchmarkAttempt,
            run_id: scope.run_id.clone(),
            session_id: Some(
                context
                    .session_id
                    .map(|id| id.to_string())
                    .unwrap_or_else(|| context.task_id.to_string()),
            ),
            task_id: context.task_id.to_string(),
            created_at_ms: task_memory::now_millis() as i64,
            state_after: Some(evohime_local_storage::execution_ledger::ActionState::Failed),
            action_id: None,
            tool_call_id: Some(tool_call_id.to_owned()),
            observation_id: None,
            receipt_id: None,
            failure_id: Some(Uuid::now_v7().to_string()),
            workflow_run_id: None,
            node_id: None,
            attempt_id: Some(scope.attempt_id.clone()),
            effect_id: None,
            model_request_id: None,
            body: evohime_local_storage::execution_ledger::ExecutionEventBody::TypedFailure {
                error_class: "tool_dispatch_rejected".into(),
                provider_error_id: None,
            },
            redaction: evohime_local_storage::execution_ledger::RedactionMeta {
                secrets_present: crate::audit::sensitive_tool_input(input),
                digest: None,
            },
        };
        let database = journal.database().lock().await;
        database
            .append_ledger_event(&event)
            .map(|_| ())
            .map_err(|_| {
                evohime_tool_runtime::ToolError::Execution("benchmark_trace_publish_failed".into())
            })
    }

    pub(super) async fn execute_tool_effect(
        &self,
        context: &ToolContext,
        name: &str,
        input: serde_json::Value,
        cancellation: CancellationToken,
    ) -> Result<evohime_tool_runtime::ToolResult, evohime_tool_runtime::ToolError> {
        if name == evohime_tool_runtime::browser_session::NAME {
            return self
                .execute_browser_session_tool(context, input, cancellation, false)
                .await;
        }
        if name == evohime_tool_runtime::local_observation::NAME {
            return self
                .execute_local_observation_tool(context, input, cancellation)
                .await;
        }
        if name == evohime_tool_runtime::image_generation::NAME {
            return self
                .execute_image_generation_tool(context, input, cancellation)
                .await;
        }
        if matches!(
            name,
            evohime_tool_runtime::sqlite_inspect::NAME
                | evohime_tool_runtime::sqlite_inspect::SCHEMA_NAME
                | evohime_tool_runtime::sqlite_inspect::QUERY_NAME
        ) {
            crate::sqlite_inspection_tool::execute(context, name, input, cancellation).await
        } else {
            self.tools
                .execute_with_cancellation(context, name, input, cancellation)
                .await
        }
    }

    async fn bounded_owner_policy_pin(
        &self,
        context: &ToolContext,
        name: &str,
        input: &serde_json::Value,
        cancellation: &CancellationToken,
    ) -> Result<evohime_permissions::PinnedPermissionPolicy, evohime_tool_runtime::ToolError> {
        // Canonical subject resolution is synchronous filesystem work; keep it
        // out of the caller's cancellation/timeout future. If the JoinHandle
        // is dropped, an eventual returned read pin is dropped with its result.
        let tools = self.tools.clone();
        let context = context.clone();
        let name = name.to_owned();
        let input = input.clone();
        let pin_worker = tokio::spawn(async move {
            tools
                .pin_local_assistant_hard_policy(&context, &name, &input)
                .await
        });
        tokio::select! {
            _ = cancellation.cancelled() => Err(evohime_tool_runtime::ToolError::Execution("cancelled_before_effect".into())),
            result = tokio::time::timeout(std::time::Duration::from_secs(2), pin_worker) => {
                result.map_err(|_| evohime_tool_runtime::ToolError::Execution("effect_busy".into()))?
                    .map_err(|_| evohime_tool_runtime::ToolError::Execution("permission_policy_stale".into()))?
            }
        }
    }

    // Keep the exact task, receipt scope, action and tool call visible at the effect boundary.
    #[allow(clippy::too_many_arguments)]
    async fn execute_owner_file_effect(
        &self,
        context: &ToolContext,
        task_id: &str,
        receipt_scope: &str,
        tool_call_id: &str,
        action_id: Uuid,
        name: &str,
        input: serde_json::Value,
        cancellation: CancellationToken,
    ) -> Result<evohime_tool_runtime::ToolResult, evohime_tool_runtime::ToolError> {
        use evohime_tool_runtime::owner_file_effect::{OwnerFileEffect, OwnerFileEffectTerminal};

        let journal = self.journal.as_ref().ok_or_else(|| {
            evohime_tool_runtime::ToolError::Execution("owner_effect_journal_unavailable".into())
        })?;
        if action_id.is_nil() || task_id.is_empty() || cancellation.is_cancelled() {
            return Err(evohime_tool_runtime::ToolError::Execution(
                "owner_effect_receipt_invalid".into(),
            ));
        }
        let chat_id = {
            let db = tokio::select! {
                _ = cancellation.cancelled() => return Err(evohime_tool_runtime::ToolError::Execution("cancelled_before_effect".into())),
                result = tokio::time::timeout(std::time::Duration::from_secs(2), journal.database().lock()) => {
                    result.map_err(|_| evohime_tool_runtime::ToolError::Execution("effect_busy".into()))?
                }
            };
            let (count, chat_id): (i64, Option<String>) = db.connection().query_row(
                "SELECT COUNT(*),MIN(chat_id) FROM local_assistant_chat_requests WHERE task_id=?1 AND state='admitted'",
                [task_id],
                |row| Ok((row.get(0)?,row.get(1)?)),
            ).map_err(|_| evohime_tool_runtime::ToolError::Execution("local_assistant_chat_not_admitted".into()))?;
            if count != 1 {
                return Err(evohime_tool_runtime::ToolError::Execution(
                    "local_assistant_chat_not_unique".into(),
                ));
            }
            chat_id.ok_or_else(|| {
                evohime_tool_runtime::ToolError::Execution(
                    "local_assistant_chat_not_admitted".into(),
                )
            })?
        };
        // This worker only reads data and computes a proposed result. A dropped
        // join handle cannot produce a file effect or hold an owner/policy pin.
        let root = context.workspace_root.clone();
        let context_for_prepare = context.clone();
        let input_for_prepare = input.clone();
        let name_for_prepare = name.to_owned();
        let prepare_worker = tokio::task::spawn_blocking(move || {
            if !evohime_tool_runtime::local_assistant_scoped_write_project_policy_allows(
                &context_for_prepare,
                &name_for_prepare,
                &input_for_prepare,
            ) {
                return Err(
                    evohime_tool_runtime::owner_file_effect::OwnerFileEffectError::Rejected(
                        "project_policy_denied",
                    ),
                );
            }
            OwnerFileEffect::prepare(&root, &name_for_prepare, input_for_prepare)
        });
        let prepared = tokio::select! {
            _ = cancellation.cancelled() => return Err(evohime_tool_runtime::ToolError::Execution("cancelled_before_effect".into())),
            result = tokio::time::timeout(std::time::Duration::from_secs(10), prepare_worker) => {
                result.map_err(|_| evohime_tool_runtime::ToolError::Execution("owner_effect_prepare_timeout".into()))?
                    .map_err(|_| evohime_tool_runtime::ToolError::Execution("owner_effect_prepare_worker_failed".into()))?
                    .map_err(|error| evohime_tool_runtime::ToolError::Execution(error.to_string()))?
            }
        };
        let binding = prepared.binding().clone();
        let permission_policy = self
            .bounded_owner_policy_pin(context, name, &input, &cancellation)
            .await?;
        if !crate::owner_effect_coordinator::permission_pin_matches(
            &permission_policy,
            &binding,
            receipt_scope,
        ) {
            return Err(evohime_tool_runtime::ToolError::PermissionDenied(
                evohime_permissions::Permission::FilesystemWrite,
            ));
        }
        let permission_revision = permission_policy.revision();
        let permission_subject = permission_policy.subject().to_owned();
        // An owner roundtrip cannot indefinitely block a policy edit. The
        // identical revision and subject are pinned again at consume; any
        // policy change during attestation rejects the operation.
        drop(permission_policy);
        let effect_id = Uuid::new_v4().to_string();
        let attempt_id = Uuid::new_v4().to_string();
        let view = crate::owner_effect_coordinator::prepare(
            journal,
            &effect_id,
            task_id,
            &chat_id,
            tool_call_id,
            &action_id.to_string(),
            &attempt_id,
            &context.task_id.to_string(),
            receipt_scope,
            permission_revision,
            &permission_subject,
            &input,
            &binding,
        )
        .await
        .map_err(|error| evohime_tool_runtime::ToolError::Execution(error.into()))?;
        let request_digest = view
            .get("request_digest")
            .and_then(serde_json::Value::as_str)
            .ok_or_else(|| {
                evohime_tool_runtime::ToolError::Execution("owner_effect_digest_missing".into())
            })?
            .to_owned();
        let (generation, lease) = match crate::owner_effect_coordinator::wait_for_owner_attestation(
            journal,
            &effect_id,
            &request_digest,
            &cancellation,
        )
        .await
        {
            Ok(value) => value,
            Err(error) => {
                let _ = crate::owner_effect_coordinator::reject_before_effect(
                    journal,
                    &effect_id,
                    &request_digest,
                    error,
                )
                .await;
                return Err(evohime_tool_runtime::ToolError::Execution(error.into()));
            }
        };
        let permission_policy = match self
            .bounded_owner_policy_pin(context, name, &input, &cancellation)
            .await
        {
            Ok(pin) => pin,
            Err(error) => {
                let _ = crate::owner_effect_coordinator::reject_before_effect(
                    journal,
                    &effect_id,
                    &request_digest,
                    "permission_policy_stale",
                )
                .await;
                return Err(error);
            }
        };
        let permit = match crate::owner_effect_coordinator::consume(
            journal,
            &effect_id,
            &request_digest,
            &lease,
            &generation,
            &binding,
            cancellation.clone(),
            context.clone(),
            input.clone(),
            permission_policy,
        )
        .await
        {
            Ok(permit) => permit,
            Err(error) => {
                let _ = crate::owner_effect_coordinator::reject_before_effect(
                    journal,
                    &effect_id,
                    &request_digest,
                    error,
                )
                .await;
                return Err(evohime_tool_runtime::ToolError::Execution(error.into()));
            }
        };
        let worker = prepared.spawn(permit);
        let terminal = match tokio::time::timeout(std::time::Duration::from_secs(35), worker).await
        {
            Ok(Ok(terminal)) => terminal,
            Ok(Err(_)) | Err(_) => {
                return Err(evohime_tool_runtime::ToolError::Execution(format!(
                    "owner_effect_pending_recovery:{}:{effect_id}",
                    action_id
                )))
            }
        };
        if !crate::owner_effect_coordinator::terminal_matches(
            journal,
            &effect_id,
            &request_digest,
            &terminal,
        )
        .await
        {
            return Err(evohime_tool_runtime::ToolError::Execution(format!(
                "owner_effect_pending_recovery:{}:{effect_id}",
                action_id
            )));
        }
        match terminal {
            OwnerFileEffectTerminal::Committed { new_hash, bytes } => {
                Ok(evohime_tool_runtime::ToolResult {
                    output: format!("{name}: owner-scoped file effect committed ({bytes} bytes)."),
                    structured: serde_json::json!({"state":"committed","operation_id":effect_id,"tool_call_id":tool_call_id,"action_id":action_id.to_string(),"new_hash":new_hash,"bytes":bytes,"permission_mode":"full"}),
                })
            }
            OwnerFileEffectTerminal::Rejected { code } => {
                Err(evohime_tool_runtime::ToolError::Execution(code.into()))
            }
            OwnerFileEffectTerminal::Unknown { code: _ } => {
                Err(evohime_tool_runtime::ToolError::Execution(format!(
                    "owner_effect_pending_recovery:{}:{effect_id}",
                    action_id
                )))
            }
        }
    }

    // Keep approval receipt identity, tool input, cancellation and image handoff explicit.
    #[allow(clippy::too_many_arguments)]
    pub(super) async fn execute_tool_after_approval(
        &self,
        context: &ToolContext,
        local_assistant_task_id: Option<&str>,
        receipt_scope: &str,
        name: &str,
        action_id: Uuid,
        tool_call_id: &str,
        pending_image: &mut Option<evohime_model_gateway::providers::ChatImage>,
        mut input: serde_json::Value,
        cancellation: CancellationToken,
    ) -> Result<evohime_tool_runtime::ToolResult, evohime_tool_runtime::ToolError> {
        if local_assistant_task_id.is_some_and(crate::local_assistant_read_only::is_task)
            && matches!(name, "write" | "edit")
        {
            return self
                .execute_owner_file_effect(
                    context,
                    local_assistant_task_id.unwrap_or_default(),
                    receipt_scope,
                    tool_call_id,
                    action_id,
                    name,
                    input,
                    cancellation,
                )
                .await;
        }
        if matches!(name, "app_control" | "app_snapshot") {
            use evohime_tool_runtime::{ToolError, ToolResult};
            if action_id.is_nil() || context.agent_depth != 0 || cancellation.is_cancelled() {
                return Err(ToolError::Execution("desktop_approval_required".into()));
            }
            let registry = self
                .module_registry
                .as_ref()
                .ok_or_else(|| ToolError::Execution("desktop_unavailable".into()))?;
            let target = crate::activity_observation::approved_target(registry, &input)
                .await
                .map_err(ToolError::Execution)?;
            if name == "app_snapshot" {
                let image = crate::window_snapshot::capture(target.clone())
                    .await
                    .map_err(ToolError::Execution)?;
                if cancellation.is_cancelled()
                    || crate::activity_observation::approved_target(registry, &input)
                        .await
                        .map_err(ToolError::Execution)?
                        != target
                {
                    return Err(ToolError::Execution("desktop_target_changed".into()));
                }
                *pending_image = Some(image);
                return Ok(ToolResult {
                    output: "Window image prepared for next model request".into(),
                    structured: serde_json::json!({"status":"prepared","pid":input["pid"]}),
                });
            }
            if matches!(
                input["operation"].as_str(),
                Some("type_document" | "save_as_document" | "verify_document_file")
            ) || (input["filename"].is_string()
                && matches!(input["operation"].as_str(), Some("type" | "enter")))
            {
                let destination = input["filename"]
                    .as_str()
                    .and_then(crate::window_snapshot::desktop_document_permission_path)
                    .ok_or_else(|| {
                        ToolError::Execution("desktop_document_destination_unavailable".into())
                    })?;
                let subject = destination.replace('\\', "/");
                let subject = subject.strip_prefix("//?/").unwrap_or(&subject);
                let check = evohime_permissions::PermissionCheck {
                    session_id: context.session_id,
                    path: Some(subject),
                    command: None,
                };
                // The window-control receipt grants only its existing ShellExecute
                // action. File access is independently checked against the exact
                // canonical destination. Never treat NeedsApproval as Allowed.
                for permission in [
                    evohime_permissions::Permission::FilesystemRead,
                    evohime_permissions::Permission::FilesystemWrite,
                ] {
                    if permission == evohime_permissions::Permission::FilesystemWrite
                        && input["operation"] == "verify_document_file"
                    {
                        continue;
                    }
                    if !matches!(
                        self.tools
                            .permissions()
                            .check_scoped(permission, &check)
                            .await,
                        evohime_permissions::PermissionDecision::Allowed
                    ) {
                        return Err(ToolError::PermissionDenied(permission));
                    }
                }
                input["approved_destination"] = serde_json::Value::String(destination);
            }
            let structured = registry
                .control_window(action_id.to_string(), target, input, cancellation)
                .await
                .map_err(ToolError::Execution)?;
            return Ok(ToolResult {
                output: structured.to_string(),
                structured,
            });
        }
        if name == evohime_tool_runtime::browser_session::NAME {
            // The durable receipt was claimed before entering this method.
            if action_id.is_nil() {
                return Err(evohime_tool_runtime::ToolError::Execution(
                    "browser_approval_required".into(),
                ));
            }
            return self
                .execute_browser_session_tool(context, input, cancellation, true)
                .await;
        }
        if name == evohime_tool_runtime::local_observation::NAME {
            return self
                .execute_local_observation_tool(context, input, cancellation)
                .await;
        }
        if name == evohime_tool_runtime::image_generation::NAME {
            return self
                .execute_image_generation_tool(context, input, cancellation)
                .await;
        }
        if matches!(
            name,
            evohime_tool_runtime::sqlite_inspect::NAME
                | evohime_tool_runtime::sqlite_inspect::SCHEMA_NAME
                | evohime_tool_runtime::sqlite_inspect::QUERY_NAME
        ) {
            crate::sqlite_inspection_tool::execute(context, name, input, cancellation).await
        } else {
            self.tools
                .execute_after_durable_approval(context, name, input, cancellation)
                .await
        }
    }

    async fn execute_browser_session_tool(
        &self,
        context: &ToolContext,
        input: serde_json::Value,
        cancellation: CancellationToken,
        approved: bool,
    ) -> Result<evohime_tool_runtime::ToolResult, evohime_tool_runtime::ToolError> {
        use evohime_tool_runtime::{ToolError, ToolPreflightDecision, ToolResult};
        let name = evohime_tool_runtime::browser_session::NAME;
        let decision = self.tools.preflight(context, name, &input).await?;
        match decision {
            ToolPreflightDecision::Allowed { .. } => {}
            ToolPreflightDecision::ApprovalRequired { .. } if approved => {}
            _ => {
                return Err(ToolError::PermissionDenied(
                    evohime_permissions::Permission::BrowserAccess,
                ))
            }
        }
        let journal = self
            .journal
            .as_ref()
            .ok_or_else(|| ToolError::Execution("browser_session_unavailable".into()))?;
        if context.agent_depth != 0 || cancellation.is_cancelled() {
            return Err(ToolError::Execution("browser_session_unavailable".into()));
        }
        // The accepted conversation binding, not model input, owns the browser.
        // Hive/console or unbound tasks have no browser scope.
        let owner = {
            let database = journal.database().lock().await;
            evohime_local_storage::domains::audit::task_binding(
                database.connection(),
                &context.task_id.to_string(),
            )
            .map_err(|_| ToolError::Execution("browser_scope_unavailable".into()))?
            .map(|(owner, _, _)| owner)
            .ok_or_else(|| ToolError::Execution("browser_scope_unavailable".into()))?
        };
        let request: crate::browser_session_runtime::BrowserInput =
            serde_json::from_value(input)
                .map_err(|_| ToolError::Execution("invalid_browser_input".into()))?;
        let key = Uuid::new_v4().to_string();
        let future = crate::browser_session_runtime::dispatch(
            journal,
            &owner,
            crate::browser_session_runtime::Origin::Agent,
            &key,
            &key,
            request,
        );
        let result = tokio::select! {
            _ = cancellation.cancelled() => return Err(ToolError::Execution("browser_cancelled".into())),
            result = tokio::time::timeout(std::time::Duration::from_secs(40), future) =>
                result.map_err(|_| ToolError::Execution("browser_timeout_unknown_outcome".into()))?,
        };
        if result["status"] != "ok" {
            return Err(ToolError::Execution(format!(
                "{}; obtain current status and a fresh snapshot; never retry an unknown action",
                result["error_code"].as_str().unwrap_or("browser_error")
            )));
        }
        Ok(ToolResult {
            output: result.to_string(),
            structured: result,
        })
    }

    async fn execute_local_observation_tool(
        &self,
        context: &ToolContext,
        input: serde_json::Value,
        cancellation: CancellationToken,
    ) -> Result<evohime_tool_runtime::ToolResult, evohime_tool_runtime::ToolError> {
        use evohime_tool_runtime::{ToolError, ToolResult};
        let invalid = || ToolError::InvalidInput {
            tool: "local_observation".into(),
            message: "Invalid observation settings".into(),
        };
        let operation = input
            .get("operation")
            .and_then(serde_json::Value::as_str)
            .filter(|s| {
                matches!(
                    *s,
                    "windows" | "inspect" | "start" | "pause" | "resume" | "stop" | "status"
                )
            })
            .ok_or_else(invalid)?;
        if operation == "windows" {
            let registry = self
                .module_registry
                .as_ref()
                .ok_or_else(|| ToolError::Execution("desktop_observation_unavailable".into()))?;
            let structured = crate::activity_observation::observation_apps(registry)
                .await
                .map_err(ToolError::Execution)?;
            return Ok(ToolResult {
                output: structured.to_string(),
                structured,
            });
        }
        let root = context
            .workspace_root
            .canonicalize()
            .map_err(|_| invalid())?;
        let mut settings = input
            .get("settings")
            .cloned()
            .unwrap_or(serde_json::Value::Null);
        if operation == "inspect" {
            let result = tokio::select! {
                _ = cancellation.cancelled() => return Err(ToolError::Execution("observation_cancelled".into())),
                result = crate::local_observation::inspect_window(&settings) => result,
            };
            let structured = result.map_err(ToolError::Execution)?;
            return Ok(ToolResult {
                output: structured.to_string(),
                structured,
            });
        }
        if operation == "start" {
            let target = settings
                .get_mut("target")
                .and_then(serde_json::Value::as_object_mut)
                .ok_or_else(invalid)?;
            // The chat tool can only write into its authorized workspace.
            target.insert("root".into(), serde_json::json!(root));
            let profile = settings
                .get("profile")
                .and_then(serde_json::Value::as_str)
                .ok_or_else(invalid)?;
            if !matches!(profile, "journal" | "markdown") {
                return Err(invalid());
            }
        }
        let result = crate::local_observation::command_for(
            evohime_desktop_ipc::generated::LocalObservationCommand {
                operation: operation.into(),
                settings_json: settings.to_string(),
            },
            Some(root),
        );
        if result
            .get("status")
            .and_then(serde_json::Value::as_str)
            .is_some_and(|s| {
                matches!(
                    s,
                    "invalid_settings"
                        | "invalid_operation"
                        | "observation_owned_by_another_task"
                        | "state_persistence_failed"
                        | "state_unavailable"
                )
            })
        {
            return Err(ToolError::Execution(result.to_string()));
        }
        Ok(ToolResult {
            output: result.to_string(),
            structured: result,
        })
    }

    async fn execute_image_generation_tool(
        &self,
        context: &ToolContext,
        input: serde_json::Value,
        cancellation: CancellationToken,
    ) -> Result<evohime_tool_runtime::ToolResult, evohime_tool_runtime::ToolError> {
        use evohime_tool_runtime::ToolError;

        let prompt = evohime_tool_runtime::image_generation::parse_prompt(&input)?.to_owned();
        let journal = self
            .journal
            .as_ref()
            .ok_or_else(|| ToolError::Execution("image_generation_storage_unavailable".into()))?;
        let settings = {
            journal
                .image_generation_settings()
                .await
                .map_err(|_| ToolError::Execution("image_generation_storage_unavailable".into()))?
        }
        .ok_or_else(|| ToolError::Execution("image_model_not_configured".into()))?;
        let Some(module_registry) = self.module_registry.clone() else {
            return Err(ToolError::Execution(
                "image_generation_service_unavailable".into(),
            ));
        };

        let job_id = Uuid::now_v7().to_string();
        let request = crate::image_generation::ImageGenerationRequest {
            job_id: job_id.clone(),
            idempotency_key: job_id,
            route_id: settings.route_id,
            model_id: settings.model_id,
            allow_cloud: true,
            operation: evohime_model_gateway::ImageOutputOperation::Generate,
            prompt,
            width: 0,
            height: 0,
            count: 1,
            mime_type: "image/png".into(),
            deadline_ms: None,
            input_images: Vec::new(),
            mask_image: None,
        };
        let runtime = crate::image_generation::ImageGenerationRuntime::new(
            journal.clone(),
            Arc::clone(&self.gateway),
        )
        .with_module_registry(module_registry);
        let task_id = context.task_id.to_string();
        let run = runtime.start(&task_id, request);
        let projection = tokio::select! {
            _ = cancellation.cancelled() => return Err(ToolError::Execution("tool cancelled".into())),
            result = tokio::time::timeout(evohime_tool_runtime::image_generation::TIMEOUT, run) => {
                result
                    .map_err(|_| ToolError::TimedOut(evohime_tool_runtime::image_generation::TIMEOUT))?
                    .map_err(|error| ToolError::Execution(error.code().into()))?
            }
        };
        if projection.state != "completed" {
            return Err(ToolError::Execution(
                projection
                    .error_code
                    .unwrap_or_else(|| "image_generation_failed".into()),
            ));
        }
        let artifacts = projection
            .result_json
            .as_ref()
            .and_then(|result| result.get("artifacts"))
            .and_then(serde_json::Value::as_array)
            .filter(|artifacts| !artifacts.is_empty() && artifacts.len() <= 4)
            .ok_or_else(|| ToolError::Execution("image_artifact_missing".into()))?;
        let artifact_metadata = artifacts
            .iter()
            .enumerate()
            .map(|(index, artifact)| {
                serde_json::json!({
                    "index": index,
                    "mime_type": artifact.get("mime_type").and_then(serde_json::Value::as_str).unwrap_or("image/png"),
                    "width": artifact.get("width").and_then(serde_json::Value::as_u64).unwrap_or(0),
                    "height": artifact.get("height").and_then(serde_json::Value::as_u64).unwrap_or(0)
                })
            })
            .collect::<Vec<_>>();
        let result = serde_json::json!({
            "status": "completed",
            "task_id": context.task_id.to_string(),
            "job_id": projection.job_id,
            "artifacts": artifact_metadata
        });
        Ok(evohime_tool_runtime::ToolResult {
            output: result.to_string(),
            structured: result,
        })
    }

    pub(super) async fn receipt_complete(
        &self,
        request: &ReceiptActionRequest,
        outcome: &recovery::ToolOutcome,
        intent: Option<&evohime_local_storage::domains::receipts::ToolIntentRecord>,
    ) -> Option<String> {
        let (Some(journal), Some(keys)) = (&self.journal, &self.receipt_keys) else {
            return None;
        };
        let output_digest = outcome
            .structured
            .get("output_digest")
            .and_then(|value| value.as_str())
            .map(str::to_owned)
            .unwrap_or_else(|| evohime_receipts::sha256_hex(outcome.output.as_bytes()));
        let mut database = journal.database().lock().await;
        let signer = CoreReceiptSigner(Arc::clone(keys));
        let mut runtime = match ReceiptRuntime::new(database.connection_mut(), &signer) {
            Ok(value) => value,
            Err(_) => return None,
        };
        let status = if outcome.ok { "succeeded" } else { "failed" };
        runtime.mark_returned(request.action_id).ok();
        let completion = runtime.complete(
            request,
            status,
            &output_digest,
            (!outcome.ok).then_some("tool_error"),
        );
        let terminal_receipt_hash = match completion {
            Ok(hash) => hash,
            Err(_) => {
                let mut recovery_code = "signature_failed";
                let pre_hash = runtime
                    .action(request.action_id)
                    .ok()
                    .flatten()
                    .and_then(|row| row.pre_receipt_hash)
                    .unwrap_or_default();
                let key_id = match keys.storage_key_id() {
                    Ok(value) => value,
                    Err(_) => {
                        recovery_code = "storage_key_unavailable";
                        "unavailable".to_owned()
                    }
                };
                let row = ProtectedActionRow {
                    schema_version: 1,
                    action_id: request.action_id.to_string(),
                    pre_receipt_hash: pre_hash,
                    tool_args_hash: evohime_receipts::runtime::canonical_call_hash(
                        &request.tool_name,
                        &request.normalized_scope,
                        &request.input,
                    )
                    .unwrap_or_default(),
                    result_status: status.to_owned(),
                    result_hash: match evohime_receipts::result_hash(&if outcome.ok {
                        serde_json::json!({"status":"succeeded","output_digest":output_digest})
                    } else {
                        serde_json::json!({"status":"failed","error_category":"tool_error"})
                    }) {
                        Ok(hash) => hash,
                        Err(error) => {
                            tracing::warn!(%error, "tool result hash serialization failed");
                            evohime_receipts::sha256_hex(b"tool_error")
                        }
                    },
                    recovery_code: recovery_code.to_owned(),
                    created_at_ms: SystemTime::now()
                        .duration_since(std::time::UNIX_EPOCH)
                        .map(|value| value.as_millis() as i64)
                        .unwrap_or_default(),
                    key_id,
                };
                if let Ok(plain) = serde_json::to_vec(&row) {
                    match keys.protect_storage(&plain) {
                        Ok(envelope) => {
                            if runtime.store_protected_envelope(&row, envelope).is_err() {
                                recovery_code = "storage_key_unavailable";
                            }
                        }
                        Err(_) => recovery_code = "storage_key_unavailable",
                    }
                } else {
                    recovery_code = "storage_key_unavailable";
                }
                if recovery_code == "storage_key_unavailable" {
                    let _ = runtime.store_unsigned_runtime_marker(
                        request.action_id,
                        "storage_key_unavailable",
                    );
                }
                let _ = runtime.mark_pending_recovery(request.action_id, recovery_code);
                return None;
            }
        };
        if let Some(intent) = intent {
            // A transformed input must not be attributed to the original intent.
            let args_match = evohime_model_provenance::canonical_args_hash(&request.input)
                .is_ok_and(|hash| hash == intent.tool_args_hash);
            if args_match {
                let repository =
                    evohime_local_storage::domains::receipts::ModelProvenanceRepository::new(
                        database.connection(),
                    );
                if repository
                    .link_tool_receipt(intent, request, &terminal_receipt_hash)
                    .is_err()
                {
                    tracing::warn!("exact tool intent receipt link unavailable");
                }
            }
        }
        Some(terminal_receipt_hash)
    }

    pub(super) async fn receipt_pending(
        &self,
        request: &ReceiptActionRequest,
        code: &str,
    ) -> Result<(), &'static str> {
        let (Some(journal), Some(keys)) = (&self.journal, &self.receipt_keys) else {
            return Err("receipt_runtime_unavailable");
        };
        let mut database =
            tokio::time::timeout(std::time::Duration::from_secs(2), journal.database().lock())
                .await
                .map_err(|_| "receipt_recovery_persist_timeout")?;
        let signer = CoreReceiptSigner(Arc::clone(keys));
        let runtime = ReceiptRuntime::new(database.connection_mut(), &signer)
            .map_err(|_| "receipt_runtime_unavailable")?;
        runtime
            .mark_pending_recovery(request.action_id, code)
            .map_err(|_| "receipt_recovery_persist_failed")
    }

    pub(super) async fn receipt_sampling_decision(
        &self,
        action_id: Uuid,
        tool: &str,
    ) -> Option<(bool, u8)> {
        let (Some(journal), Some(keys)) = (&self.journal, &self.receipt_keys) else {
            return None;
        };
        let mut database = journal.database().lock().await;
        let signer = CoreReceiptSigner(Arc::clone(keys));
        let runtime = ReceiptRuntime::new(database.connection_mut(), &signer).ok()?;
        let (rate, version) = runtime.audit_sampling_config().ok()?;
        Some((
            evohime_receipts::runtime::sampled_read_only(&action_id.to_string(), tool, rate),
            version,
        ))
    }

    pub(super) async fn receipt_unsampled_marker(
        &self,
        action_id: Uuid,
        tool: &str,
        scope: &str,
        input: &serde_json::Value,
        policy_version: u8,
    ) {
        let (Some(journal), Some(keys)) = (&self.journal, &self.receipt_keys) else {
            return;
        };
        let Ok(call_hash) = evohime_receipts::runtime::canonical_call_hash(tool, scope, input)
        else {
            return;
        };
        let mut database = journal.database().lock().await;
        let signer = CoreReceiptSigner(Arc::clone(keys));
        if let Ok(runtime) = ReceiptRuntime::new(database.connection_mut(), &signer) {
            let _ = runtime.store_unsampled_read_only_marker(
                action_id,
                tool,
                &call_hash,
                policy_version,
            );
        }
    }
}
