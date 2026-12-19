use super::*;

pub(super) async fn handle(state: Arc<Mutex<CoordinatorState>>, command: CoreCommand) {
    match command {
        CoreCommand::CreateDiagnosticsSnapshot {
            project_id,
            conversation_id,
            run_id,
            max_event_count,
            max_log_bytes,
            protocol_major,
            expected_protocol_major,
            provider,
            approval_required,
            tools,
            reply,
        } => {
            let journal = state.lock().await.journal.clone();
            let result = async {
                    let started = std::time::Instant::now();
                    let (schema_version, recovery) = match &journal {
                        Some(journal) => {
                            let (_, version) = journal.storage_snapshot().await.map_err(|e| e.to_string())?;
                            let recovery = journal.recovery_probe().await.map_err(|e| e.to_string())?;
                            (version, recovery)
                        }
                        None => (0, crate::doctor::RecoveryProbe {
                            state: "NOT_CONFIGURED".into(),
                            unknown_effects: 0,
                            lease_expired: false,
                            blocked_runs: 0,
                            resumable_runs: 0,
                        }),
                    };
                    let tools_ok = tools.registered_tools >= tools.expected_tools
                        && tools.unavailable_tools.is_empty()
                        && tools.degraded_tools == 0
                        && tools.manifest_issues.is_empty();
                    let doctor = serde_json::json!({
                        "contract_version": 1,
                        "checks": [
                            {"id":"storage", "status": if schema_version > 0 { "OK" } else { "BLOCKED" }, "summary":"Хранилище и схема доступны", "action":"Действий не требуется"},
                            {"id":"pipe", "status": if protocol_major == Some(expected_protocol_major) { "OK" } else { "BLOCKED" }, "summary":"Core pipe доступен", "action":"Проверь версии UI и Core"},
                            {"id":"provider", "status": if provider.configured && provider.metadata_valid { "OK" } else { "WARN" }, "summary":format!("Метаданные провайдера: configured={}, metadata_valid={}; сетевой запрос не выполнялся", provider.configured, provider.metadata_valid), "action":"Проверь настройки и доступность выбранной модели"},
                            {"id":"recovery", "status": if recovery.state == "BLOCKED" { "BLOCKED" } else if recovery.state == "CLEAN" { "OK" } else { "WARN" }, "summary": format!("Recovery: {}; unknown_effects={}; lease_expired={}; blocked_runs={}; resumable_runs={}", recovery.state, recovery.unknown_effects, recovery.lease_expired, recovery.blocked_runs, recovery.resumable_runs), "action":"Проверь неизвестные эффекты и lease; не повторяй непроверенные операции"},
                            {"id":"permissions", "status": if approval_required { "WARN" } else { "OK" }, "summary":"Политика разрешений проверена", "action":"Подтверди требуемое разрешение явно"},
                            {"id":"tools", "details": crate::support_bundle::tool_availability_details(&tools), "status": if tools_ok { "OK" } else { "WARN" }, "summary":format!("Tools: registered={}/{}; available={}; degraded={}; unavailable={}; missing_dependencies={}; manifest_issues={}", tools.registered_tools, tools.expected_tools, tools.available_tools, tools.degraded_tools, tools.unavailable_tools.len(), tools.missing_dependencies.len(), tools.manifest_issues.len()), "action":"Открой Doctor для имён недоступных tools и зависимостей"}
                        ]
                    });
                    let doctor_json = serde_json::to_vec(&doctor).map_err(|e| e.to_string())?;
                    let run_status = if run_id.is_empty() {
                        String::new()
                    } else {
                        let run = journal
                            .as_ref()
                            .ok_or_else(|| "run_not_found".to_owned())?
                            .get_run(&run_id)
                            .await
                            .map_err(|e| e.to_string())?
                            .ok_or_else(|| "run_not_found".to_owned())?;
                        run.status
                    };
                    crate::support_bundle::build_snapshot(&doctor_json, conversation_id, run_id, run_status, max_event_count, max_log_bytes, started.elapsed().as_millis() as u64)
                }.await;
            let _ = reply.send(result);
            let _ = project_id;
        }
        CoreCommand::ExportDoctorLogs {
            destination_path,
            reply,
        } => {
            let result = crate::export::export_logs(std::path::Path::new(&destination_path))
                .map_err(|error| format!("{error:?}"))
                .and_then(|summary| {
                    summary
                        .to_bounded_json()
                        .map(|json| json.into_bytes())
                        .map_err(|error| error.to_string())
                });
            let _ = reply.send(result);
        }
        CoreCommand::CreateDatabaseBackup {
            operation_id,
            destination_path,
            progress,
            reply,
        } => {
            let cancellation = CancellationToken::new();
            let (journal, events) = {
                let guard = state.lock().await;
                (guard.journal.clone(), guard.events.clone())
            };
            state
                .lock()
                .await
                .backup_cancellations
                .insert(operation_id.clone(), cancellation.clone());
            let background_permit = state.lock().await.background_tasks.try_acquire();
            let Some(background_permit) = background_permit else {
                state
                    .lock()
                    .await
                    .backup_cancellations
                    .remove(&operation_id);
                let _ = reply.send(Err("background task capacity is exhausted".into()));
                return;
            };
            tokio::spawn(async move {
                let _background_permit = background_permit;
                let result = async {
                    let journal =
                        journal.ok_or_else(|| "storage journal is not configured".to_string())?;
                    let start_payload = serde_json::to_vec(&serde_json::json!({
                        "operation_id": operation_id,
                        "result": "started",
                        "destination_name": safe_file_name(&destination_path),
                    }))
                    .map_err(|error| error.to_string())?;
                    journal
                        .record_audit(&operation_id, "storage.started", &start_payload)
                        .await
                        .map_err(|error| error.to_string())?;
                    let operation_for_events = operation_id.clone();
                    let progress = progress;
                    let operation_cancellation = cancellation.clone();
                    let result = journal
                        .create_database_backup_with_cancel(
                            std::path::Path::new(&destination_path),
                            env!("CARGO_PKG_VERSION"),
                            move |item| {
                                let _ = progress.send(item.clone());
                                let _ = events.blocking_send(CoreEvent::StorageProgress {
                                    operation_id: operation_for_events.clone(),
                                    progress: item,
                                });
                            },
                            move || operation_cancellation.is_cancelled(),
                        )
                        .await
                        .map_err(|error| error.to_string());
                    let audit = serde_json::to_vec(&serde_json::json!({
                        "operation_id": operation_id,
                        "result": if result.is_ok() { "created" } else if result.as_ref().err().is_some_and(|error| error.to_string().contains("cancelled")) { "cancelled" } else { "failed" },
                        "destination_name": safe_file_name(&destination_path),
                        "error_category": result.as_ref().err().map(|error| error_category(error)),
                    }))
                    .map_err(|error| error.to_string())?;
                    journal
                        .record_audit(&operation_id, "storage.completed", &audit)
                        .await
                        .map_err(|error| error.to_string())?;
                    result.and_then(|value| {
                        serde_json::to_vec(&value).map_err(|error| error.to_string())
                    })
                    }
                    .await;
                state
                    .lock()
                    .await
                    .backup_cancellations
                    .remove(&operation_id);
                let _ = reply.send(result);
            });
        }
        CoreCommand::PrepareDatabaseRestore {
            operation_id,
            backup_path,
            reply,
        } => {
            let journal = state.lock().await.journal.clone();
            let result = async {
                let preview = LocalDatabase::preview_backup(&backup_path)
                    .map_err(|error| error.to_string())?;
                let approval_id = uuid::Uuid::new_v4().to_string();
                state
                    .lock()
                    .await
                    .backup_approvals
                    .insert(approval_id.clone(), backup_path.clone());
                if let Some(journal) = journal {
                    let payload = serde_json::to_vec(&serde_json::json!({
                        "operation_id": operation_id,
                        "result": "previewed",
                        "backup_name": safe_file_name(&backup_path),
                        "schema_version": preview.schema_version,
                        "checksum_sha256": preview.checksum_sha256,
                    }))
                    .map_err(|error| error.to_string())?;
                    journal
                        .record_audit(&operation_id, "storage.previewed", &payload)
                        .await
                        .map_err(|error| error.to_string())?;
                }
                serde_json::to_vec(&serde_json::json!({
                    "operation_id": operation_id,
                    "approval_id": approval_id,
                    "preview": preview,
                }))
                .map_err(|error| error.to_string())
            }
            .await;
            let _ = reply.send(result);
        }
        CoreCommand::RestoreDatabase {
            operation_id,
            backup_path,
            approval_id,
            progress,
            reply,
        } => {
            let cancellation = CancellationToken::new();
            let approved = {
                let mut guard = state.lock().await;
                guard
                    .backup_approvals
                    .get(&approval_id)
                    .is_some_and(|path| path == &backup_path)
                    .then(|| guard.backup_approvals.remove(&approval_id))
                    .flatten()
                    .is_some()
            };
            let (journal, events) = {
                let guard = state.lock().await;
                (guard.journal.clone(), guard.events.clone())
            };
            if approved {
                state
                    .lock()
                    .await
                    .backup_cancellations
                    .insert(operation_id.clone(), cancellation.clone());
            }
            let background_permit = state.lock().await.background_tasks.try_acquire();
            let Some(background_permit) = background_permit else {
                if approved {
                    state
                        .lock()
                        .await
                        .backup_cancellations
                        .remove(&operation_id);
                }
                let _ = reply.send(Err("background task capacity is exhausted".into()));
                return;
            };
            tokio::spawn(async move {
                let _background_permit = background_permit;
                let result = async {
                    if !approved {
                        if let Some(journal) = &journal {
                            let payload = serde_json::to_vec(&serde_json::json!({
                                "operation_id": operation_id,
                                "result": "rejected",
                                "backup_name": safe_file_name(&backup_path),
                                "error_category": "approval",
                            }))
                            .map_err(|error| error.to_string())?;
                            journal
                                .record_audit(&operation_id, "storage.restore.rejected", &payload)
                                .await
                                .map_err(|error| error.to_string())?;
                        }
                        return Err("restore approval is missing or does not match the preview".into());
                    }
                    let journal = journal.ok_or_else(|| "storage journal is not configured".to_string())?;
                    let (database_path, _) = journal
                        .storage_snapshot()
                        .await
                        .map_err(|error| error.to_string())?;
                    let safety_path = database_path.with_file_name(format!(
                        "{}.pre-restore-{}.evohime",
                        safe_file_stem(&database_path),
                        uuid::Uuid::new_v4()
                    ));
                    let operation_for_events = operation_id.clone();
                    let progress = progress;
                    let operation_cancellation = cancellation.clone();
                    let restore = journal
                        .restore_database_with_cancel(
                            std::path::Path::new(&backup_path),
                            &safety_path,
                            env!("CARGO_PKG_VERSION"),
                            move |item| {
                                let _ = progress.send(item.clone());
                                let _ = events.blocking_send(CoreEvent::StorageProgress {
                                    operation_id: operation_for_events.clone(),
                                    progress: item,
                                });
                            },
                            move || operation_cancellation.is_cancelled(),
                        )
                        .await;
                    let audit = serde_json::to_vec(&serde_json::json!({
                        "operation_id": operation_id,
                        "result": if restore.is_ok() { "restored" } else if restore.as_ref().err().is_some_and(|error| error.to_string().contains("cancelled")) { "cancelled" } else { "failed" },
                        "backup_name": safe_file_name(&backup_path),
                        "error_category": restore.as_ref().err().map(|error| error_category(&error.to_string())),
                    }))
                    .map_err(|error| error.to_string())?;
                    journal
                        .record_audit(&operation_id, "storage.restore.completed", &audit)
                        .await
                        .map_err(|error| error.to_string())?;
                    restore
                        .map(|value| serde_json::to_vec(&value).map_err(|error| error.to_string()))
                        .map_err(|error| error.to_string())?
                    }
                    .await;
                state
                    .lock()
                    .await
                    .backup_cancellations
                    .remove(&operation_id);
                let _ = reply.send(result);
            });
        }
        CoreCommand::CancelDatabaseOperation {
            operation_id,
            reply,
        } => {
            let accepted = state
                .lock()
                .await
                .backup_cancellations
                .get(&operation_id)
                .map(CancellationToken::cancel)
                .is_some();
            let result = serde_json::to_vec(&serde_json::json!({
                "operation_id": operation_id,
                "accepted": accepted,
            }))
            .map_err(|error| error.to_string());
            let _ = reply.send(result);
        }
        CoreCommand::SaveResearchEvidence {
            work_item_id,
            source_kind,
            source_ref,
            title,
            publisher,
            content_type,
            raw_excerpt,
            retrieved_at_ms,
            ttl_ms,
            reply,
        } => {
            let journal = state.lock().await.journal.clone();
            let result = async {
                let journal =
                    journal.ok_or_else(|| "storage journal is not configured".to_string())?;
                if work_item_id.trim().is_empty() {
                    return Err("work_item_id must not be empty".to_string());
                }
                if source_ref.trim().is_empty() || title.trim().is_empty() || ttl_ms == 0 {
                    return Err("invalid research evidence fields".to_string());
                }
                let captured_at_ms = SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap_or_default()
                    .as_millis() as u64;
                let excerpt_sha256 = crate::sha256_hex(raw_excerpt.as_bytes());
                let evidence = serde_json::json!({
                    "source": {
                        "url": source_ref,
                        "title": title,
                        "publisher": publisher,
                        "content_type": content_type,
                        "retrieved_at_ms": retrieved_at_ms,
                    },
                    "excerpt": raw_excerpt,
                    "excerpt_sha256": excerpt_sha256,
                    "captured_at_ms": captured_at_ms,
                    "ttl_ms": ttl_ms,
                });
                let id = uuid::Uuid::new_v4().to_string();
                let record = evohime_local_storage::research_store::ResearchEvidenceRecord {
                    id: id.clone(),
                    source_kind: source_kind.clone(),
                    source_ref,
                    redacted_excerpt: raw_excerpt,
                    source_hash: excerpt_sha256.clone(),
                    fetched_at: captured_at_ms.to_string(),
                    ttl_seconds: ttl_ms.div_ceil(1_000),
                    provenance_link: Some(work_item_id.clone()),
                };
                journal.save_research_evidence(&record).await?;
                TaskCoordinator::record_audit(
                    &state,
                    crate::audit::AuditKind::Evidence,
                    work_item_id.clone(),
                    "research.evidence.saved",
                    [
                        ("evidence_id".to_owned(), id.clone()),
                        ("source_kind".to_owned(), source_kind),
                        ("source_hash".to_owned(), excerpt_sha256),
                    ],
                )
                .await;
                serde_json::to_vec(&serde_json::json!({
                    "id": id,
                    "work_item_id": work_item_id,
                    "evidence": evidence,
                }))
                .map_err(|error| error.to_string())
            }
            .await;
            let _ = reply.send(result);
        }
        CoreCommand::ListResearchEvidence {
            work_item_id,
            reply,
        } => {
            let journal = state.lock().await.journal.clone();
            let result = async {
                let journal =
                    journal.ok_or_else(|| "storage journal is not configured".to_string())?;
                let records = journal.list_research_evidence(&work_item_id).await?;
                serde_json::to_vec(&serde_json::json!({
                    "work_item_id": work_item_id,
                    "records": records,
                }))
                .map_err(|error| error.to_string())
            }
            .await;
            let _ = reply.send(result);
        }
        CoreCommand::PersistResearchFetchOutcome {
            work_item_id,
            outcome_json,
            reply,
        } => {
            let journal = state.lock().await.journal.clone();
            let result = async {
                let journal =
                    journal.ok_or_else(|| "storage journal is not configured".to_string())?;
                if work_item_id.trim().is_empty() {
                    return Err("work_item_id must not be empty".to_string());
                }
                let evidence = outcome_json
                    .get("evidence")
                    .ok_or_else(|| "missing evidence in research.fetch_url response".to_string())?;
                let source_url = evidence
                    .get("source")
                    .and_then(|s| s.get("url"))
                    .and_then(|v| v.as_str())
                    .ok_or_else(|| "invalid evidence.source.url in research.fetch_url response".to_string())?;
                let excerpt = evidence
                    .get("excerpt")
                    .and_then(|v| v.as_str())
                    .ok_or_else(|| "invalid evidence.excerpt in research.fetch_url response".to_string())?;
                let excerpt_sha256 = evidence
                    .get("excerpt_sha256")
                    .and_then(|v| v.as_str())
                    .ok_or_else(|| "invalid evidence.excerpt_sha256 in research.fetch_url response".to_string())?;
                let captured_at_ms = evidence
                    .get("captured_at_ms")
                    .and_then(|v| v.as_u64())
                    .unwrap_or(0);
                let ttl_ms = evidence
                    .get("ttl_ms")
                    .and_then(|v| v.as_u64())
                    .unwrap_or(0);
                let citation_url = outcome_json
                    .get("citation")
                    .and_then(|c| c.get("url"))
                    .and_then(|v| v.as_str())
                    .unwrap_or(source_url)
                    .to_owned();
                let source_hash = outcome_json
                    .get("citation")
                    .and_then(|c| c.get("source_hash"))
                    .and_then(|v| v.as_str())
                    .unwrap_or(excerpt_sha256)
                    .to_owned();
                let id = uuid::Uuid::new_v4().to_string();
                let record = evohime_local_storage::research_store::ResearchEvidenceRecord {
                    id: id.clone(),
                    source_kind: "url".to_string(),
                    source_ref: source_url.to_owned(),
                    redacted_excerpt: excerpt.to_owned(),
                    source_hash: excerpt_sha256.to_owned(),
                    fetched_at: captured_at_ms.to_string(),
                    ttl_seconds: ttl_ms.div_ceil(1_000),
                    provenance_link: Some(work_item_id.clone()),
                };
                journal.save_research_evidence(&record).await?;
                TaskCoordinator::record_audit(
                    &state,
                    crate::audit::AuditKind::Evidence,
                    work_item_id.clone(),
                    "research.fetch.completed",
                    [
                        ("evidence_id".to_owned(), id.clone()),
                        ("url".to_owned(), citation_url),
                        ("source_hash".to_owned(), source_hash),
                    ],
                )
                .await;
                serde_json::to_vec(&serde_json::json!({
                    "id": id,
                    "work_item_id": work_item_id,
                    "state": outcome_json.get("state").cloned().unwrap_or(serde_json::Value::Null),
                    "evidence": evidence,
                    "citation": outcome_json.get("citation").cloned().unwrap_or(serde_json::Value::Null),
                    "source_revision": outcome_json.get("source_revision").cloned().unwrap_or(serde_json::Value::Null),
                    "evidence_item": outcome_json.get("evidence_item").cloned().unwrap_or(serde_json::Value::Null),
                }))
                .map_err(|error| error.to_string())
            }
            .await;
            let _ = reply.send(result);
        }
        _ => unreachable!("command routed to the wrong coordinator domain"),
    }
}
