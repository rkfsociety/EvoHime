use super::*;

/// Подключает permission-аудит к локальному append-only журналу Core.
///
/// PermissionEngine сохраняет короткий bounded-журнал для быстрых проверок,
/// а этот sink делает те же переходы durable и доступными через историю задачи.
pub async fn attach_permission_audit_sink(
    journal: EventJournal,
    tools: &std::sync::Arc<ToolRegistry>,
) -> tokio::task::JoinHandle<()> {
    let (sender, mut receiver) = mpsc::unbounded_channel();
    tools.permissions().attach_audit_sender(sender).await;
    tokio::spawn(async move {
        while let Some(entry) = receiver.recv().await {
            let Ok(payload) = serde_json::to_vec(&entry) else {
                continue;
            };
            let _ = journal
                .record_audit(&entry.task_id.to_string(), "approval.audit", &payload)
                .await;
        }
    })
}

/// Periodically purges terminal `receipt_approval_intents` rows past their
/// retention window (01.3 ApprovalGC). `ReceiptRuntime::approval_gc` already
/// re-checks the recovery guard phase/generation inside its own short
/// transaction on every call, so calling it unconditionally on a timer is
/// safe even while Recovery is still running — it will simply no-op.
pub fn spawn_approval_gc(
    journal: EventJournal,
    keys: Arc<ReceiptKeyManager>,
) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        loop {
            tokio::time::sleep(std::time::Duration::from_secs(60)).await;
            let now_ms = SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|value| value.as_millis() as i64)
                .unwrap_or_default();
            let mut database = journal.database().lock().await;
            let signer = CoreReceiptSigner(Arc::clone(&keys));
            if let Ok(runtime) = ReceiptRuntime::new(database.connection_mut(), &signer) {
                let _ = runtime.approval_gc(now_ms);
            }
        }
    })
}

/// Stage 01.4 retention v1: periodically compacts a per-key prefix once it
/// is both past the 90-day/100,000-row bound and free of any pending
/// action, signing a `ReceiptCheckpointV1` before deleting anything.
/// `retention_candidates` never returns a cutoff that would delete a
/// pending row, and `compact_chain` re-checks that guard itself inside the
/// same transaction as the delete — this loop only decides *when* to try,
/// never bypasses either check.
pub fn spawn_receipt_retention(
    journal: EventJournal,
    keys: Arc<ReceiptKeyManager>,
) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        loop {
            tokio::time::sleep(std::time::Duration::from_secs(6 * 60 * 60)).await;
            let now_ms = SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|value| value.as_millis() as i64)
                .unwrap_or_default();
            let mut database = journal.database().lock().await;
            let signer = CoreReceiptSigner(Arc::clone(&keys));
            let Ok(mut runtime) = ReceiptRuntime::new(database.connection_mut(), &signer) else {
                continue;
            };
            let Ok(candidates) = runtime.retention_candidates(now_ms) else {
                continue;
            };
            for (key_id, cutoff_sequence) in candidates {
                let _ = runtime.compact_chain(&key_id, cutoff_sequence);
            }
        }
    })
}

/// Model-request retention runs once at startup and then every six hours.
/// The repository performs the policy and closure checks transactionally, so
/// this task may safely overlap with a new request checkpoint.
pub fn spawn_model_provenance_retention(journal: EventJournal) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        loop {
            let now_ms = SystemTime::now()
                .duration_since(SystemTime::UNIX_EPOCH)
                .map(|value| value.as_millis() as i64)
                .unwrap_or_default();
            let cutoff =
                now_ms - evohime_model_provenance::PROVENANCE_RETENTION_DAYS * 24 * 60 * 60 * 1000;
            let _ = journal.retain_model_provenance(cutoff).await;
            tokio::time::sleep(std::time::Duration::from_secs(6 * 60 * 60)).await;
        }
    })
}

/// Этап 04.2 ambient retention: истёкший текст транскриптов, истёкшие
/// метаданные эпизодов, истёкшие tombstone и состарившиеся ambient-строки
/// durable journal.
///
/// В отличие от `spawn_approval_gc` и `spawn_receipt_retention`, стартовый
/// прогон выполняется **до** первого `sleep`. Там `sleep` стоит перед
/// работой, поэтому копия того же цикла не почистила бы ничего при запуске:
/// база, открытая с просроченными строками, оставалась бы грязной ещё час.
/// Отмену эти задачи сегодня не используют, и ambient не вводит её в
/// одиночку: `CancellationToken` здесь появится тогда же, когда у остальных.
pub fn spawn_ambient_retention(journal: EventJournal) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        loop {
            let now_ms = SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|value| value.as_millis() as u64)
                .unwrap_or_default();
            let _ = journal.purge_ambient(now_ms).await;
            tokio::time::sleep(std::time::Duration::from_secs(
                evohime_listener_contract::PURGE_INTERVAL_SECONDS,
            ))
            .await;
        }
    })
}

/// Removes workspace search indexes that have not been used for 90 days and
/// compacts the database while Core has no active tasks or database readers.
pub fn spawn_workspace_index_maintenance(
    journal: EventJournal,
    coordinator: TaskCoordinator,
) -> tokio::task::JoinHandle<()> {
    const RETENTION_MS: i64 = 90 * 24 * 60 * 60 * 1000;
    const MINIMUM_FREE_BYTES: u64 = 64 * 1024 * 1024;
    const CHECK_INTERVAL: std::time::Duration = std::time::Duration::from_secs(60 * 60);
    const INITIAL_INDEX_CHECK: std::time::Duration = std::time::Duration::from_secs(30);

    tokio::spawn(async move {
        let mut compaction_failures = 0u8;
        let mut compaction_suppressed = false;
        let mut index_separation_finished = false;
        let mut separation_failures = 0u8;
        loop {
            tokio::time::sleep(if index_separation_finished {
                CHECK_INTERVAL
            } else {
                INITIAL_INDEX_CHECK
            })
            .await;
            if coordinator.has_active_tasks().await {
                continue;
            }
            let Ok(database) = Arc::clone(&journal.database).try_lock_owned() else {
                continue;
            };
            let Some(pool_maintenance) = journal.database_pool.try_begin_maintenance() else {
                continue;
            };
            if coordinator.has_active_tasks().await {
                continue;
            }

            if !index_separation_finished {
                let pool = Arc::clone(&journal.database_pool);
                let cancelled = Arc::new(std::sync::atomic::AtomicBool::new(false));
                let worker_cancelled = Arc::clone(&cancelled);
                let mut worker = tokio::task::spawn_blocking(move || {
                    let _pool_maintenance = pool_maintenance;
                    let mut database = database;
                    let started = std::time::Instant::now();
                    let result = database.separate_workspace_index_with_progress(
                        worker_cancelled,
                        |phase, elapsed| {
                            tracing::info!(
                                phase,
                                elapsed_ms = elapsed.as_millis() as u64,
                                "workspace index separation phase"
                            )
                        },
                    );
                    pool.invalidate();
                    tracing::info!(
                        elapsed_ms = started.elapsed().as_millis() as u64,
                        "workspace index separation attempt completed"
                    );
                    result
                });
                let result = loop {
                    tokio::select! {
                        result = &mut worker => break result,
                        () = tokio::time::sleep(std::time::Duration::from_secs(1)) => {
                            if coordinator.has_active_tasks().await {
                                cancelled.store(true, std::sync::atomic::Ordering::Relaxed);
                            }
                        }
                    }
                };
                match result {
                    Ok(Ok(())) => index_separation_finished = true,
                    Ok(Err(error))
                        if cancelled.load(std::sync::atomic::Ordering::Relaxed)
                            && workspace_separation_was_cancelled(&error) =>
                    {
                        tracing::info!("workspace index separation deferred for active work");
                    }
                    Ok(Err(error)) => {
                        separation_failures = separation_failures.saturating_add(1);
                        tracing::warn!(%error, "workspace index separation failed");
                    }
                    Err(error) => {
                        separation_failures = separation_failures.saturating_add(1);
                        tracing::warn!(%error, "workspace index separation worker failed");
                    }
                }
                if separation_failures >= 3 {
                    index_separation_finished = true;
                    tracing::warn!("workspace index separation paused after three failed attempts");
                }
                continue;
            }

            let cutoff_ms = task_memory::now_millis() as i64 - RETENTION_MS;
            let allow_compaction = !compaction_suppressed;
            let result = tokio::task::spawn_blocking(move || {
                let _pool_maintenance = pool_maintenance;
                let mut database = database;
                let purge = database
                    .purge_unused_workspace_indexes(cutoff_ms)
                    .map_err(|error| error.to_string())?;
                let index_data_removed = purge.documents_removed > 0
                    || purge.chunks_removed > 0
                    || purge.fts_rows_removed > 0
                    || purge.vector_rows_removed > 0;
                let minimum_free_bytes = if index_data_removed {
                    0
                } else {
                    MINIMUM_FREE_BYTES
                };
                let compaction = if allow_compaction || index_data_removed {
                    database
                        .compact_if_reclaimable(minimum_free_bytes)
                        .map_err(|error| error.to_string())
                } else {
                    Ok(evohime_local_storage::workspace_index_usage_store::DatabaseCompactionResult::NotNeeded)
                };
                Ok::<_, String>((purge, compaction))
            })
            .await;

            match result {
                Ok(Ok((purge, compaction))) => {
                    let index_data_removed = purge.documents_removed > 0
                        || purge.chunks_removed > 0
                        || purge.fts_rows_removed > 0
                        || purge.vector_rows_removed > 0;
                    if index_data_removed {
                        compaction_failures = 0;
                        compaction_suppressed = false;
                    }
                    match compaction {
                        Ok(evohime_local_storage::workspace_index_usage_store::DatabaseCompactionResult::Compacted) => {
                            compaction_failures = 0;
                            compaction_suppressed = false;
                            tracing::info!(
                                workspaces_removed = purge.workspaces_removed,
                                documents_removed = purge.documents_removed,
                                chunks_removed = purge.chunks_removed,
                                fts_rows_removed = purge.fts_rows_removed,
                                vector_rows_removed = purge.vector_rows_removed,
                                "workspace index maintenance completed and database compacted"
                            );
                        }
                        Ok(evohime_local_storage::workspace_index_usage_store::DatabaseCompactionResult::Busy) => {
                            compaction_failures = compaction_failures.saturating_add(1);
                            tracing::debug!("workspace database compaction deferred because SQLite is busy");
                        }
                        Ok(evohime_local_storage::workspace_index_usage_store::DatabaseCompactionResult::NotNeeded) => {
                            if purge.workspaces_removed > 0 {
                                tracing::info!(
                                    workspaces_removed = purge.workspaces_removed,
                                    documents_removed = purge.documents_removed,
                                    chunks_removed = purge.chunks_removed,
                                    fts_rows_removed = purge.fts_rows_removed,
                                    vector_rows_removed = purge.vector_rows_removed,
                                    "workspace indexes purged; SQLite has no reclaimable pages to compact"
                                );
                            }
                        }
                        Err(error) => {
                            compaction_failures = compaction_failures.saturating_add(1);
                            tracing::warn!(%error, "workspace database compaction failed");
                        }
                    }
                    if compaction_failures >= 3 && !compaction_suppressed {
                        compaction_suppressed = true;
                        tracing::warn!(
                            "workspace database compaction paused after three failed attempts"
                        );
                    }
                }
                Ok(Err(error)) => {
                    tracing::warn!(%error, "workspace index maintenance failed");
                }
                Err(error) => {
                    tracing::warn!(%error, "workspace index maintenance worker failed");
                }
            }
        }
    })
}

fn workspace_separation_was_cancelled(error: &evohime_local_storage::StorageError) -> bool {
    match error {
        evohime_local_storage::StorageError::InvalidInput(message) => {
            message == "workspace index separation cancelled"
        }
        evohime_local_storage::StorageError::Sqlite(rusqlite::Error::SqliteFailure(error, _)) => {
            error.code == rusqlite::ErrorCode::OperationInterrupted
        }
        _ => false,
    }
}
