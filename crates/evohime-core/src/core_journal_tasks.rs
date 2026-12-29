use super::*;

impl EventJournal {
    /// Loads one work item by identifier.
    pub async fn get_work_item(&self, id: &str) -> Result<Option<WorkItemRecord>, StorageError> {
        let database = self.database.lock().await;
        database.get_work_item(id)
    }

    /// Creates a work item in durable storage.
    pub async fn create_work_item(
        &self,
        item: &WorkItemRecord,
    ) -> Result<WorkItemRecord, StorageError> {
        let database = self.database.lock().await;
        database.create_work_item(item)
    }

    /// Updates a work item only when its stored version matches `expected_version`.
    pub async fn update_work_item_status(
        &self,
        id: &str,
        expected_version: i64,
        status: &str,
    ) -> Result<WorkItemRecord, StorageError> {
        let database = self.database.lock().await;
        database.update_work_item_status(id, expected_version, status)
    }

    /// Adds a dependency edge between two work items.
    pub async fn add_dependency(
        &self,
        from_id: &str,
        to_id: &str,
        kind: &str,
    ) -> Result<(), StorageError> {
        let database = self.database.lock().await;
        database.add_dependency(from_id, to_id, kind)
    }

    /// Lists work items using the requested bounded query.
    pub async fn list_work_items(
        &self,
        project_id: &str,
    ) -> Result<Vec<WorkItemRecord>, StorageError> {
        let database = self.database.lock().await;
        database.list_work_items(project_id)
    }

    /// Returns the dependency graph for a task.
    pub async fn list_task_graph(
        &self,
        project_id: &str,
    ) -> Result<(Vec<WorkItemRecord>, Vec<(String, String, String)>), StorageError> {
        let database = self.database.lock().await;
        Ok((
            database.list_work_items(project_id)?,
            database.list_dependencies(project_id)?,
        ))
    }

    /// Returns the next work item whose dependencies are ready.
    pub async fn next_ready_task(
        &self,
        project_id: &str,
    ) -> Result<Option<WorkItemRecord>, StorageError> {
        let database = self.database.lock().await;
        database.next_ready(project_id)
    }

    /// Imports a validated product-requirements document into durable work items.
    pub async fn import_prd(
        &self,
        provenance_id: &str,
        project_id: &str,
        origin: &str,
        version: &str,
        source_text: &str,
        tasks: &[ImportedTask],
    ) -> Result<Vec<WorkItemRecord>, StorageError> {
        let database = self.database.lock().await;
        database.import_prd(
            provenance_id,
            project_id,
            origin,
            version,
            source_text,
            tasks,
        )
    }

    /// Persists a versioned snapshot for a task.
    pub async fn save_snapshot(
        &self,
        id: &str,
        run_id: &str,
        workspace_hash: &str,
        payload: &[u8],
    ) -> Result<evohime_local_storage::SnapshotRecord, StorageError> {
        let database = self.database.lock().await;
        database.save_snapshot(id, run_id, workspace_hash, payload)
    }

    /// Loads the newest persisted snapshot for a task, if one exists.
    pub async fn latest_snapshot_for_task(
        &self,
        task_id: &str,
    ) -> Result<Option<evohime_local_storage::SnapshotRecord>, StorageError> {
        let database = self.database.lock().await;
        database.latest_snapshot_for_task(task_id)
    }

    /// Loads a snapshot by its identifier.
    pub async fn get_snapshot(
        &self,
        snapshot_id: &str,
    ) -> Result<Option<evohime_local_storage::SnapshotRecord>, StorageError> {
        let database = self.database.lock().await;
        database.get_snapshot(snapshot_id)
    }

    /// Loads a run record by its identifier.
    pub async fn get_run(
        &self,
        run_id: &str,
    ) -> Result<Option<evohime_local_storage::RunRecord>, StorageError> {
        let database = self.database.lock().await;
        database.get_run(run_id)
    }

    /// Records intent to perform a build effect before dispatch.
    pub async fn begin_build_effect(
        &self,
        run_id: &str,
        task_id: &str,
        intent_hash: &str,
    ) -> Result<RunEffectRecord, StorageError> {
        let database = self.database.lock().await;
        if crate::local_assistant_chat_lifecycle::admission_fenced(
            database.connection(),
            None,
            task_id,
        )? {
            return Err(StorageError::InvalidRunEffect(
                "chat lifecycle reconciliation required".into(),
            ));
        }
        if database.task_has_unresolved_effect(task_id, run_id)? {
            return Err(StorageError::InvalidRunEffect(
                "another run has an unresolved effect for this task".into(),
            ));
        }
        let effect_id = format!("effect-{run_id}");
        let checkpoint = RunCheckpointRecord {
            run_id: run_id.into(),
            checkpoint_id: format!("checkpoint-{run_id}"),
            stage: "build".into(),
            node_id: "bounded-build".into(),
            attempt: 1,
            input_hash: intent_hash.into(),
            state_json: serde_json::to_vec(&serde_json::json!({
                "stage": "build", "intent_hash": intent_hash
            }))?,
            pending_effects_json: serde_json::to_vec(&vec![effect_id.clone()])?,
            committed_at: String::new(),
        };
        let effect = RunEffectRecord {
            effect_id: effect_id.clone(),
            run_id: run_id.into(),
            node_id: "bounded-build".into(),
            kind: "bounded_build".into(),
            idempotency_key: format!("{run_id}:bounded-build"),
            immutable_intent_hash: intent_hash.into(),
            state: "prepared".into(),
            started_at: None,
            completed_at: None,
            result_hash: None,
        };
        let run = RunRecord {
            id: run_id.into(),
            work_item_id: task_id.into(),
            status: "running".into(),
            policy_snapshot: Vec::new(),
            role_snapshot: Vec::new(),
            skill_snapshot: Vec::new(),
            model_route_snapshot: Vec::new(),
        };
        let stored = database.prepare_run_effect(&run, &checkpoint, &effect)?;
        // A selected Environment Profile applies only at a run boundary.  The
        // current application snapshot is copied once; retry/recovery cannot
        // replace the profile revision that this run started with.
        evohime_local_storage::execution_environment_profiles_store::bind_current_to_run(
            database.connection(),
            run_id,
            "application:application",
            crate::task_memory::now_millis() as i64,
        )?;
        if stored.immutable_intent_hash != intent_hash {
            return Err(StorageError::InvalidRunEffect(
                "intent hash conflict".into(),
            ));
        }
        match stored.state.as_str() {
            "prepared" => {
                database.acquire_run_lease(run_id, &format!("lease-{run_id}"), "core", 1, 30)?;
                database.mark_effect_executing(&effect_id)
            }
            "executing" => Err(StorageError::InvalidRunEffect(
                "effect is already executing".into(),
            )),
            "completed_success" | "completed_failure" | "unknown" => Err(
                StorageError::InvalidRunEffect(format!("effect is already {}", stored.state)),
            ),
            _ => Err(StorageError::InvalidRunEffect(format!(
                "unsupported state {}",
                stored.state
            ))),
        }
    }

    /// Marks a previously recorded build effect as completed.
    pub async fn complete_build_effect(
        &self,
        run_id: &str,
        success: bool,
        result_hash: Option<&str>,
    ) -> Result<RunEffectRecord, StorageError> {
        let database = self.database.lock().await;
        let effect =
            database.complete_run_effect(&format!("effect-{run_id}"), success, result_hash)?;
        database.update_run_status(run_id, if success { "completed" } else { "failed" })?;
        database.release_run_lease(run_id, &format!("lease-{run_id}"), "core", 1)?;
        Ok(effect)
    }

    /// Extends the lease for a build effect that is still running.
    pub async fn heartbeat_build_effect(
        &self,
        run_id: &str,
    ) -> Result<evohime_local_storage::RunLeaseRecord, StorageError> {
        let database = self.database.lock().await;
        database.heartbeat_run_lease(run_id, &format!("lease-{run_id}"), "core", 1, 30)
    }

    /// Records the start of an agent run before dispatching its effects.
    pub async fn begin_agent_run(
        &self,
        run_id: &str,
        task_id: &str,
        intent_hash: &str,
    ) -> Result<RunEffectRecord, StorageError> {
        let database = self.database.lock().await;
        if crate::local_assistant_chat_lifecycle::admission_fenced(
            database.connection(),
            None,
            task_id,
        )? {
            return Err(StorageError::InvalidRunEffect(
                "chat lifecycle reconciliation required".into(),
            ));
        }
        if database.task_has_unresolved_effect(task_id, run_id)? {
            return Err(StorageError::InvalidRunEffect(
                "another run has an unresolved effect for this task".into(),
            ));
        }
        let effect_id = format!("effect-{run_id}");
        let effect = RunEffectRecord {
            effect_id: effect_id.clone(),
            run_id: run_id.into(),
            node_id: "agent-task".into(),
            kind: "agent_task".into(),
            idempotency_key: format!("{run_id}:agent-task"),
            immutable_intent_hash: intent_hash.into(),
            state: "prepared".into(),
            started_at: None,
            completed_at: None,
            result_hash: None,
        };
        let stored = database.prepare_agent_run_effect(&effect, task_id)?;
        if stored.immutable_intent_hash != intent_hash {
            return Err(StorageError::InvalidRunEffect(
                "intent hash conflict".into(),
            ));
        }
        match stored.state.as_str() {
            "prepared" => {
                database.acquire_agent_run_lease(
                    run_id,
                    &format!("lease-{run_id}"),
                    "core",
                    1,
                    30,
                )?;
                database.mark_agent_effect_executing(&effect_id)
            }
            "executing" => Err(StorageError::InvalidRunEffect(
                "effect is already executing".into(),
            )),
            "completed_success" | "completed_failure" | "unknown" => Err(
                StorageError::InvalidRunEffect(format!("effect is already {}", stored.state)),
            ),
            _ => Err(StorageError::InvalidRunEffect(format!(
                "unsupported state {}",
                stored.state
            ))),
        }
    }

    /// Extends the lease for an agent run that is still active.
    pub async fn heartbeat_agent_run(
        &self,
        run_id: &str,
    ) -> Result<evohime_local_storage::RunLeaseRecord, StorageError> {
        let database = self.database.lock().await;
        database.heartbeat_agent_run_lease(run_id, &format!("lease-{run_id}"), "core", 1, 30)
    }

    /// Completes an agent run and records its final outcome.
    pub async fn complete_agent_run(
        &self,
        run_id: &str,
        success: bool,
    ) -> Result<RunEffectRecord, StorageError> {
        let database = self.database.lock().await;
        let effect =
            database.complete_agent_run_effect(&format!("effect-{run_id}"), success, None)?;
        database.release_agent_run_lease(run_id, &format!("lease-{run_id}"), "core", 1)?;
        Ok(effect)
    }

    /// Reconciles a build effect whose outcome may be unknown after interruption.
    pub async fn reconcile_build_effect(
        &self,
        run_id: &str,
        success: bool,
        evidence: &serde_json::Value,
    ) -> Result<evohime_local_storage::RunReconciliationRecord, StorageError> {
        let database = self.database.lock().await;
        let record = database.reconcile_run_effect(
            &format!("effect-{run_id}"),
            success,
            "bounded_build_snapshot",
            &serde_json::to_vec(evidence)?,
        )?;
        if record.state == "reconciled_success" {
            database.complete_recovered_run(run_id)?;
        }
        Ok(record)
    }

    /// Recovers task and effect state left by a previous Core process.
    pub async fn recover_after_restart(
        &self,
    ) -> Result<Vec<evohime_local_storage::RecoveredRunRecord>, StorageError> {
        let database = self.database.lock().await;
        database.recover_unknown_effects()
    }

    /// Recovers interrupted tasks and reconciles their outstanding effects.
    pub async fn recover_and_reconcile_after_restart(
        &self,
    ) -> Result<Vec<evohime_local_storage::RunReconciliationRecord>, StorageError> {
        let recovered = {
            let database = self.database.lock().await;
            database.recover_unknown_effects()?;
            database.pending_recovery_effects()?
        };
        // Workspace reads run outside the database lock.
        let mut file_resumes = std::collections::HashMap::new();
        for record in &recovered {
            if record.kind == "agent_task" {
                if let Some((_, _, evidence)) = crate::file_effect_recovery::verified_mutation(
                    self,
                    &record.work_item_id,
                    &record.run_id,
                )
                .await?
                {
                    file_resumes.insert(record.run_id.clone(), evidence);
                }
            }
        }
        let database = self.database.lock().await;
        let mut reconciliations = Vec::with_capacity(recovered.len());
        for record in recovered {
            // Durable recovery state machine: RECOVERING -> RECONCILING -> terminal.
            // Each stage uses a distinct idempotency key so a crash between
            // stages replays safely (transition_recovery treats a repeated
            // (idempotency_key, state) pair as a no-op and rejects a reused
            // key against a different state).
            let recovery_transition =
                |state, idempotency_key: &str, verifier: &str, evidence: &[u8], decision: &str| {
                    if record.kind == "agent_task" {
                        database.transition_agent_recovery(
                            evohime_local_storage::RecoveryTransitionInput {
                                run_id: &record.run_id,
                                next: state,
                                effect_id: &record.effect_id,
                                idempotency_key,
                                verifier,
                                evidence_json: evidence,
                                decision,
                            },
                        )
                    } else {
                        database.transition_recovery(
                            evohime_local_storage::RecoveryTransitionInput {
                                run_id: &record.run_id,
                                next: state,
                                effect_id: &record.effect_id,
                                idempotency_key,
                                verifier,
                                evidence_json: evidence,
                                decision,
                            },
                        )
                    }
                };
            let current = if record.kind == "agent_task" {
                database.latest_agent_recovery(&record.run_id)?
            } else {
                database.latest_recovery_for_effect(&record.run_id, &record.effect_id)?
            };
            if current
                .as_ref()
                .is_some_and(|entry| entry.effect_id != record.effect_id)
            {
                continue;
            }
            let current_state = current.as_ref().map(|entry| entry.state);
            if matches!(
                current_state,
                Some(
                    RecoveryState::Resumable
                        | RecoveryState::Failed
                        | RecoveryState::WaitingApproval
                )
            ) {
                continue;
            }
            if current_state.is_none() {
                recovery_transition(
                    RecoveryState::Recovering,
                    &format!("{}:{}:recovering", record.run_id, record.effect_id),
                    "startup",
                    br#"{"reason":"process_restart"}"#,
                    "recovery_started",
                )?;
            }
            if current_state.is_none() || current_state == Some(RecoveryState::Recovering) {
                recovery_transition(
                    RecoveryState::Reconciling,
                    &format!("{}:{}:reconciling", record.run_id, record.effect_id),
                    if record.kind == "agent_task" {
                        "task_event_journal"
                    } else {
                        "bounded_build_snapshot"
                    },
                    br#"{"reason":"verifying_outcome"}"#,
                    "verifier_started",
                )?;
            }

            enum AgentOutcome {
                Completed,
                Failed,
                Unknown,
            }

            let (outcome, verifier, idempotency_key, evidence) = if record.kind == "agent_task" {
                let terminal_event = find_terminal_task_event(&database, &record)?;
                // A fenced read-only run has no external mutation to replay.
                // Persist its interruption as a failed effect so a new,
                // independently fenced attempt can be scheduled on startup.
                let read_only_resume = terminal_event.is_none()
                    && crate::task_resume::verified_envelope(
                        &database,
                        &record.work_item_id,
                        &record.run_id,
                    )?
                    .is_some();
                let file_resume = if terminal_event.is_none() && !read_only_resume {
                    file_resumes.remove(&record.run_id)
                } else {
                    None
                };
                let outcome = match terminal_event
                    .as_ref()
                    .map(|event| event.event_type.as_str())
                {
                    Some("task.completed") => AgentOutcome::Completed,
                    Some("task.failed" | "task.stopped" | "task.cancelled") => AgentOutcome::Failed,
                    _ if read_only_resume || file_resume.is_some() => AgentOutcome::Failed,
                    _ => AgentOutcome::Unknown,
                };
                let decision = match outcome {
                    AgentOutcome::Completed => "completed",
                    AgentOutcome::Failed => "failed",
                    AgentOutcome::Unknown => "blocked",
                };
                let verifier = if read_only_resume {
                    "read_only_resume_v1"
                } else if file_resume.is_some() {
                    "file_effects_resume_v1"
                } else {
                    "task_event_journal"
                };
                let idempotency_key = format!("{}:agent-task", record.run_id);
                let evidence = serde_json::json!({
                    "run_id": record.run_id,
                    "effect_id": record.effect_id,
                    "idempotency_key": idempotency_key,
                    "verifier": verifier,
                    "file_evidence": file_resume,
                    "terminal_event": terminal_event.as_ref().map(|event| serde_json::json!({
                        "event_type": event.event_type,
                        "sequence_id": event.sequence_id,
                    })),
                    "decision": decision,
                });
                (outcome, verifier, idempotency_key, evidence)
            } else {
                let snapshot_id: Option<String> = database
                    .connection()
                    .query_row(
                        "SELECT s.id FROM snapshots s WHERE s.run_id = ?1
                           AND EXISTS (SELECT 1 FROM run_effects e WHERE e.run_id = s.run_id
                             AND e.effect_id = ?2 AND e.kind = 'bounded_build')
                           AND (SELECT COUNT(*) FROM run_effects WHERE run_id = s.run_id) = 1
                         ORDER BY s.created_at DESC, s.id DESC LIMIT 1",
                        rusqlite::params![record.run_id, record.effect_id],
                        |row| row.get(0),
                    )
                    .optional()?;
                let success = snapshot_id.is_some();
                let verifier = "bounded_build_snapshot";
                let idempotency_key =
                    format!("{}:{}:bounded-build", record.run_id, record.effect_id);
                let evidence = serde_json::json!({
                    "run_id": record.run_id,
                    "effect_id": record.effect_id,
                    "idempotency_key": idempotency_key,
                    "verifier": verifier,
                    "snapshot_id": snapshot_id,
                    "decision": if success { "applied" } else { "blocked" },
                });
                (
                    if success {
                        AgentOutcome::Completed
                    } else {
                        AgentOutcome::Unknown
                    },
                    verifier,
                    idempotency_key,
                    evidence,
                )
            };
            let evidence_bytes = serde_json::to_vec(&evidence)?;
            let reconciliation = if record.kind == "agent_task" {
                match outcome {
                    AgentOutcome::Completed => database.reconcile_agent_run_effect(
                        &record.effect_id,
                        true,
                        verifier,
                        &evidence_bytes,
                    )?,
                    AgentOutcome::Failed => database.reconcile_agent_run_effect_terminal_failure(
                        &record.effect_id,
                        verifier,
                        &evidence_bytes,
                    )?,
                    AgentOutcome::Unknown => database.reconcile_agent_run_effect(
                        &record.effect_id,
                        false,
                        verifier,
                        &evidence_bytes,
                    )?,
                }
            } else {
                database.reconcile_run_effect(
                    &record.effect_id,
                    matches!(outcome, AgentOutcome::Completed),
                    verifier,
                    &evidence_bytes,
                )?
            };
            // A previous process may have committed the reconciliation
            // before the final ledger transition. Its durable outcome wins.
            let outcome = match reconciliation.state.as_str() {
                "reconciled_success" => AgentOutcome::Completed,
                "reconciled_failed" => AgentOutcome::Failed,
                _ => AgentOutcome::Unknown,
            };
            if current_state == Some(RecoveryState::Blocked)
                && matches!(outcome, AgentOutcome::Unknown)
            {
                continue;
            }
            let evidence_bytes = &reconciliation.evidence_json;
            let evidence: serde_json::Value = serde_json::from_slice(evidence_bytes)?;
            let verifier = reconciliation.verifier.as_str();
            if record.kind != "agent_task" && matches!(outcome, AgentOutcome::Completed) {
                database.complete_recovered_run(&record.run_id)?;
            }
            let (audit_event_type, next_recovery_state, recovery_suffix, decision_label) =
                match outcome {
                    AgentOutcome::Completed => (
                        "run.reconciliation.completed",
                        RecoveryState::Resumable,
                        "resumable",
                        "applied",
                    ),
                    AgentOutcome::Failed => (
                        "run.reconciliation.completed",
                        RecoveryState::Failed,
                        "failed",
                        "failed",
                    ),
                    AgentOutcome::Unknown => (
                        "run.recovery.blocked",
                        RecoveryState::Blocked,
                        "blocked",
                        "blocked",
                    ),
                };
            append_recovery_event_once(
                &database,
                &record.work_item_id,
                audit_event_type,
                evidence_bytes,
            )?;
            append_recovery_event_once(
                &database,
                &record.work_item_id,
                "run.reconciliation.audit",
                &serde_json::to_vec(&serde_json::json!({
                    "effect_id": record.effect_id,
                    "idempotency_key": idempotency_key,
                    "verifier": verifier,
                    "evidence": evidence,
                    "decision": decision_label,
                }))?,
            )?;

            recovery_transition(
                next_recovery_state,
                &format!("{}:{}:{}", record.run_id, record.effect_id, recovery_suffix),
                verifier,
                evidence_bytes,
                decision_label,
            )?;

            reconciliations.push(reconciliation);
        }

        Ok(reconciliations)
    }

    /// Persists an audit record associated with the task journal.
    pub async fn record_audit(
        &self,
        subject_id: &str,
        event_type: &str,
        payload: &[u8],
    ) -> Result<i64, StorageError> {
        let database = self.database.lock().await;
        database.append_event(subject_id, event_type, payload)
    }

    /// Returns the ordered history associated with a task.
    pub async fn task_history(
        &self,
        task_id: &str,
        limit: usize,
    ) -> Result<Vec<EventRecord>, StorageError> {
        let database = self.database.lock().await;
        database.read_task_events(task_id, limit)
    }

    /// Writes an event only if its deduplication key has not already been recorded.
    pub async fn record_deduplicated(
        &self,
        client_id: &str,
        request_id: &str,
        command_hash: &str,
        result: &[u8],
    ) -> Result<Option<Vec<u8>>, StorageError> {
        let database = self.database.lock().await;
        database.record_deduplicated(client_id, request_id, command_hash, result)
    }

    /// Atomically records a TaskCheckpoint user action and its idempotency
    /// result. The event and dedup row must commit together: otherwise a
    /// reconnect between the two writes could either repeat the action or
    /// report a success that is absent from the journal.
    pub async fn record_task_checkpoint_action(
        &self,
        task_id: &str,
        request_id: &str,
        command_hash: &str,
        event_payload: &[u8],
        result: &[u8],
    ) -> Result<Option<Vec<u8>>, StorageError> {
        let mut database = self.database.lock().await;
        let transaction = database.connection_mut().transaction()?;
        let existing = transaction
            .query_row(
                "SELECT command_hash, result FROM command_dedup
                 WHERE client_id = 'task-checkpoint-ipc' AND request_id = ?1",
                [request_id],
                |row| Ok((row.get::<_, String>(0)?, row.get::<_, Vec<u8>>(1)?)),
            )
            .optional()?;
        if let Some((stored_hash, stored_result)) = existing {
            if stored_hash == command_hash {
                transaction.commit()?;
                return Ok(Some(stored_result));
            }
            return Err(StorageError::DeduplicationConflict {
                client_id: "task-checkpoint-ipc".into(),
                request_id: request_id.into(),
            });
        }
        transaction.execute(
            "INSERT INTO events(task_id, event_type, payload)
             VALUES (?1, 'task.checkpoint.action', ?2)",
            rusqlite::params![task_id, event_payload],
        )?;
        transaction.execute(
            "INSERT INTO command_dedup(client_id, request_id, command_hash, result)
             VALUES ('task-checkpoint-ipc', ?1, ?2, ?3)",
            rusqlite::params![request_id, command_hash, result],
        )?;
        transaction.commit()?;
        Ok(None)
    }
}

fn find_terminal_task_event(
    database: &evohime_local_storage::LocalDatabase,
    record: &evohime_local_storage::RecoveredRunRecord,
) -> Result<Option<EventRecord>, StorageError> {
    // Unscoped legacy events are proof only for a task with one persisted
    // attempt. A newer attempt's terminal event must not resolve an old run.
    let mut statement = database.connection().prepare(
        "SELECT ev.sequence_id, ev.task_id, ev.event_type, ev.payload, ev.created_at
         FROM events ev JOIN agent_run_effects e ON e.task_id = ev.task_id
         WHERE e.effect_id = ?1 AND e.run_id = ?2 AND e.started_at IS NOT NULL
           AND ev.created_at >= e.started_at
           AND ev.event_type IN ('task.completed', 'task.failed', 'task.stopped', 'task.cancelled')
         ORDER BY ev.sequence_id DESC",
    )?;
    let unique_attempt: bool = database.connection().query_row(
        "SELECT COUNT(*) = 1 FROM agent_run_effects WHERE task_id = ?1",
        [&record.work_item_id],
        |row| row.get(0),
    )?;
    let rows = statement.query_map(rusqlite::params![record.effect_id, record.run_id], |row| {
        Ok(EventRecord {
            sequence_id: row.get(0)?,
            task_id: row.get(1)?,
            event_type: row.get(2)?,
            payload: row.get(3)?,
            created_at: row.get(4)?,
        })
    })?;
    for row in rows {
        let event = row?;
        let Ok(payload) = serde_json::from_slice::<serde_json::Value>(&event.payload) else {
            continue;
        };
        let Some(payload) = payload.as_object() else {
            continue;
        };
        match payload.get("run_id") {
            Some(value) if value.as_str() == Some(record.run_id.as_str()) => {
                return Ok(Some(event));
            }
            None if unique_attempt => return Ok(Some(event)),
            _ => {}
        }
    }
    Ok(None)
}

fn append_recovery_event_once(
    database: &evohime_local_storage::LocalDatabase,
    task_id: &str,
    event_type: &str,
    payload: &[u8],
) -> Result<(), StorageError> {
    database.connection().execute(
        "INSERT INTO events(task_id, event_type, payload)
         SELECT ?1, ?2, ?3 WHERE NOT EXISTS (
             SELECT 1 FROM events WHERE task_id = ?1 AND event_type = ?2 AND payload = ?3
         )",
        rusqlite::params![task_id, event_type, payload],
    )?;
    Ok(())
}
