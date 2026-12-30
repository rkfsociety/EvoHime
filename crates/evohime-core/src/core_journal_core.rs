use super::*;

// Unknown or inaccessible owners are treated as alive. PID reuse can delay
// cleanup, but cannot cause a live worker to be fenced.
fn child_owner_alive(owner: &str) -> bool {
    let Ok(pid) = owner.parse::<u32>() else {
        return true;
    };
    if pid == 0 || pid == std::process::id() {
        return true;
    }
    #[cfg(windows)]
    {
        use windows_sys::Win32::Foundation::{CloseHandle, ERROR_INVALID_PARAMETER};
        use windows_sys::Win32::System::Threading::{
            OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
        };
        let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
        if handle.is_null() {
            return std::io::Error::last_os_error().raw_os_error()
                != Some(ERROR_INVALID_PARAMETER as i32);
        }
        unsafe { CloseHandle(handle) };
        true
    }
    #[cfg(target_os = "linux")]
    {
        match std::fs::metadata(format!("/proc/{pid}")) {
            Ok(_) => true,
            Err(error) => error.kind() != std::io::ErrorKind::NotFound,
        }
    }
    #[cfg(not(any(windows, target_os = "linux")))]
    {
        true
    }
}

fn record_workspace_index_usage(
    database: &evohime_local_storage::LocalDatabase,
    workspace_root: &std::path::Path,
) -> Result<(), crate::workspace_rag::RagError> {
    let workspace_key = crate::workspace_rag::workspace_key(workspace_root)?;
    database.record_workspace_index_use(&workspace_key, crate::task_memory::now_millis() as i64)?;
    Ok(())
}

impl EventJournal {
    pub(crate) async fn checkout_read_database(
        &self,
    ) -> Result<crate::core_journal::PreparedDatabaseLease, StorageError> {
        let pool = Arc::clone(&self.database_pool);
        tokio::task::spawn_blocking(move || pool.checkout())
            .await
            .map_err(|error| {
                StorageError::InvalidInput(format!("database checkout worker failed: {error}"))
            })?
    }

    /// Opens the Core event journal and separate settings database.
    ///
    /// The journal creates an independent prepared-database pool for concurrent
    /// reads while writes are serialized through a bounded queue. Legacy settings
    /// are synchronized before Core accepts work.
    ///
    /// # Errors
    ///
    /// Returns [`StorageError`] if database migration, settings synchronization,
    /// pool setup, or writer startup fails.
    pub fn open(path: impl AsRef<std::path::Path>) -> Result<Self, StorageError> {
        Self::open_with_startup_observer(path, |_, _| {})
    }

    /// Opens the journal and reports completed startup stages to the caller.
    ///
    /// The observer receives only a stable stage name and elapsed duration;
    /// it cannot change the storage or recovery contract.
    ///
    /// # Errors
    ///
    /// Returns the same storage errors as [Self::open].
    pub fn open_with_startup_observer(
        path: impl AsRef<std::path::Path>,
        mut observe: impl FnMut(&'static str, std::time::Duration),
    ) -> Result<Self, StorageError> {
        let path = path.as_ref().to_path_buf();
        let started = std::time::Instant::now();
        let database = LocalDatabase::open_with_migrations(&path)?;
        let core_instance_id = uuid::Uuid::new_v4().to_string();
        crate::owner_effect_coordinator::recover_startup(
            database.connection(),
            crate::task_memory::now_millis() as i64,
            &core_instance_id,
        )
        .map_err(|error| {
            StorageError::InvalidInput(format!("owner effect recovery failed: {error}"))
        })?;
        observe("database_prepare", started.elapsed());
        tracing::info!(
            elapsed_ms = started.elapsed().as_millis() as u64,
            "core journal database prepared"
        );
        let started = std::time::Instant::now();
        let settings_path = Self::settings_database_path(&path);
        let settings_database =
            evohime_local_storage::settings_database::SettingsDatabase::open(settings_path)?;
        settings_database.synchronize_legacy(&database)?;
        observe("settings_sync", started.elapsed());
        tracing::info!(
            elapsed_ms = started.elapsed().as_millis() as u64,
            "core settings synchronized"
        );
        let database = Arc::new(Mutex::new(database));
        let settings_database = Arc::new(Mutex::new(settings_database));
        let started = std::time::Instant::now();
        let database_pool = PreparedDatabasePool::new(&path)?;
        observe("database_read_pool", started.elapsed());
        tracing::info!(
            elapsed_ms = started.elapsed().as_millis() as u64,
            "core database read pool prepared"
        );
        let worker_database = database.clone();
        let (sender, receiver) = std::sync::mpsc::sync_channel::<JournalWrite>(256);
        std::thread::Builder::new()
            .name("evohime-journal-writer".into())
            .spawn(move || {
                while let Ok(JournalWrite(write, result, enqueued_at)) = receiver.recv() {
                    let queue_wait_ms = enqueued_at.elapsed().as_secs_f64() * 1000.0;
                    tracing::debug!(
                        queue_wait_ms,
                        "core event journal writer queue wait completed"
                    );
                    let mut database = worker_database.blocking_lock();
                    let _ = result.send(write(&mut database));
                }
            })
            .map_err(|error| {
                StorageError::InvalidInput(format!("journal writer failed to start: {error}"))
            })?;
        Ok(Self {
            database,
            settings_database,
            database_path: Arc::new(path),
            database_pool,
            browser_sessions: Arc::new(Mutex::new(Default::default())),
            workspace_index_bootstrap: Arc::new(Mutex::new(())),
            owner_effect_gate: Arc::new(Mutex::new(())),
            owner_effect_active: Arc::new(std::sync::Mutex::new(None)),
            owner_shell_generations: Arc::new(std::sync::Mutex::new(
                std::collections::HashSet::new(),
            )),
            owner_effect_core_instance_id: core_instance_id,
            writer: Arc::new(sender),
            #[cfg(test)]
            test_fail_after_primary: Arc::new(std::sync::atomic::AtomicBool::new(false)),
        })
    }

    fn settings_database_path(event_database_path: &std::path::Path) -> std::path::PathBuf {
        if event_database_path == std::path::Path::new(":memory:") {
            return std::path::PathBuf::from(":memory:");
        }
        let stem = event_database_path
            .file_stem()
            .and_then(std::ffi::OsStr::to_str)
            .unwrap_or("events");
        let file_name = if stem == "events" {
            "settings.db".to_owned()
        } else {
            format!("{stem}.settings.db")
        };
        event_database_path.with_file_name(file_name)
    }

    #[cfg(test)]
    pub(crate) fn fail_next_record_after_primary(&self) {
        self.test_fail_after_primary
            .store(true, std::sync::atomic::Ordering::SeqCst);
    }

    /// Startup gate for Core: reconcile active dispatchable requests before
    /// accepting a new model call, then run one bounded retention pass.
    pub async fn recover_model_provenance_on_startup(
        &self,
    ) -> Result<(usize, usize), StorageError> {
        let recovered = self.recover_model_requests().await?;
        let cutoff = task_memory::now_millis() as i64
            - evohime_model_provenance::PROVENANCE_RETENTION_DAYS * 24 * 60 * 60 * 1000;
        let pruned = self.retain_model_provenance(cutoff).await?;
        Ok((recovered, pruned))
    }

    /// Публикует один bounded `core_start` execution-ledger event для этого
    /// Core instance (план 08-2 п.5). Вызывается ровно один раз при старте,
    /// до `reconcile_ledger_on_startup`.
    pub async fn record_ledger_core_start(
        &self,
        core_instance_id: &str,
    ) -> Result<i64, StorageError> {
        let database = self.database.lock().await;
        database.record_core_start(core_instance_id)
    }

    /// Reconciliation незавершённых typed actions при старте Core (план
    /// 08-2 п.5): классифицирует по dispatch marker в `run_effects` и
    /// публикует read-only reconciliation-события, не переписывая исходные.
    pub async fn reconcile_ledger_on_startup(
        &self,
    ) -> Result<Vec<(String, evohime_local_storage::domains::audit::ActionState)>, StorageError>
    {
        let database = self.database.lock().await;
        database.reconcile_ledger_on_startup()
    }

    /// Общий доступ к базе для контрактов плана 01: ledger, scratchpad и
    /// artifact store работают против той же мигрированной базы.
    pub fn database(&self) -> &Arc<Mutex<LocalDatabase>> {
        &self.database
    }

    /// Returns the separate Core-owned settings database.
    pub fn settings_database(
        &self,
    ) -> &Arc<Mutex<evohime_local_storage::settings_database::SettingsDatabase>> {
        &self.settings_database
    }

    /// Returns the shared Core gate for owner-effect protocol and authority changes.
    pub(crate) fn owner_effect_gate(&self) -> Arc<Mutex<()>> {
        Arc::clone(&self.owner_effect_gate)
    }

    /// Returns the filesystem path used to open this journal's database.
    pub fn database_path(&self) -> &std::path::Path {
        self.database_path.as_ref()
    }

    /// После перезапуска незавершённый continuation не возобновляется
    /// вслепую: Core переводит его в blocked до явного запуска пользователем.
    pub async fn recover_continuation_runs(&self) -> Result<usize, StorageError> {
        let database = self.database.lock().await;
        let runs = evohime_local_storage::domains::runs::list_running_runs(database.connection())?;
        let mut recovered = 0;
        for run in runs {
            if evohime_local_storage::domains::runs::transition_run(
                database.connection(),
                &run.run_id,
                "running",
                "blocked",
                Some("core_restart_requires_explicit_resume"),
                crate::task_memory::now_millis() as i64,
            )? {
                recovered += 1;
            }
        }
        Ok(recovered)
    }

    /// Fences interrupted child checkpoints when the server starts.
    pub async fn fence_interrupted_children(&self) -> Result<usize, StorageError> {
        let database = self.database.lock().await;
        let count =
            evohime_local_storage::domains::agents::ChildStoreSql::fence_interrupted_children(
                database.connection(),
                task_memory::now_millis() as i64,
                child_owner_alive,
            )
            .map_err(|error| StorageError::InvalidInput(error.to_string()))?;
        Ok(count)
    }

    /// A dispatched retained-child message has an uncertain external outcome
    /// after restart. Mark it unknown and never retry it blindly.
    pub async fn recover_retained_children(&self) -> Result<(u32, u32), StorageError> {
        let database = self.database.lock().await;
        let unknown =
            evohime_local_storage::domains::agents::RetainedChildStore::reconcile_all_unknown(
                database.connection(),
            )
            .map_err(|error| StorageError::InvalidInput(error.to_string()))?;
        let expired = evohime_local_storage::domains::agents::RetainedChildStore::expire_due(
            database.connection(),
            task_memory::now_millis(),
        )
        .map_err(|error| StorageError::InvalidInput(error.to_string()))?;
        Ok((unknown, expired))
    }

    /// A Core restart cannot rehydrate worker process memory. Running kernel
    /// manifests are fenced as crashed and require an explicit reset/start
    /// path instead of an automatic retry.
    pub async fn recover_analysis_kernels(&self) -> Result<usize, StorageError> {
        let database = self.database.lock().await;
        let store =
            evohime_local_storage::analysis_kernel::AnalysisKernelStore::new(database.connection());
        let sessions = store.list_running_sessions()?;
        let mut recovered = 0;
        let mut crashed_ids = Vec::new();
        for session in sessions {
            store.set_status(
                &session.id,
                session.revision,
                evohime_local_storage::analysis_kernel::KernelStatus::Crashed,
                task_memory::now_millis() as i64,
            )?;
            crashed_ids.push(session.id.clone());
            store.append_event(
                &session.id,
                "runtime.recovered",
                br#"{"disposition":"crashed_no_memory_rehydrate"}"#,
                task_memory::now_millis() as i64,
            )?;
            recovered += 1;
        }
        drop(database);
        #[cfg(windows)]
        if std::env::var_os("EVOHIME_LAUNCH_CONTEXT").is_some() {
            for kernel_id in crashed_ids {
                let _ = crate::analysis_kernel::supervisor_command(serde_json::json!({
                    "op": "kernel_stop",
                    "kernel_id": kernel_id,
                }))
                .await;
            }
        }
        Ok(recovered)
    }

    /// Builds and atomically publishes one Core-owned workspace RAG
    /// generation. Progress is bounded by the scanner contract; callers may
    /// forward the returned final projection to UI without exposing paths
    /// outside the selected workspace.
    pub async fn index_workspace_knowledge(
        &self,
        workspace_root: &std::path::Path,
        rebuild: bool,
        cancellation: &CancellationToken,
        progress: impl FnMut(crate::workspace_rag::IndexProgress) + Send + 'static,
    ) -> Result<crate::workspace_rag::IndexSummary, crate::workspace_rag::RagError> {
        let database_pool = Arc::clone(&self.database_pool);
        let workspace_root = workspace_root.to_path_buf();
        let cancellation = cancellation.clone();
        tokio::task::spawn_blocking(move || {
            let mut database = database_pool.checkout().map_err(|error| {
                crate::workspace_rag::RagError::InvalidConfig(error.to_string())
            })?;
            let Some(database) = database.database_mut() else {
                return Err(crate::workspace_rag::RagError::InvalidConfig(
                    "workspace database lease is empty".into(),
                ));
            };
            record_workspace_index_usage(database, &workspace_root)?;
            crate::workspace_rag::index_workspace(
                database.connection_mut(),
                &workspace_root,
                &crate::workspace_rag::IndexConfig::default(),
                rebuild,
                || cancellation.is_cancelled(),
                progress,
            )
        })
        .await
        .map_err(|error| crate::workspace_rag::RagError::InvalidConfig(error.to_string()))?
    }

    /// Ensures a workspace has a published RAG index, serializing concurrent
    /// first-use bootstrap attempts across tasks. Existing indexes are left
    /// untouched; failures remain best-effort at the caller.
    pub(crate) async fn ensure_workspace_indexed(
        &self,
        workspace_root: &std::path::Path,
        cancellation: &CancellationToken,
    ) -> Result<Option<crate::workspace_rag::IndexSummary>, crate::workspace_rag::RagError> {
        let _guard = tokio::select! {
            _ = cancellation.cancelled() => return Err(crate::workspace_rag::RagError::Cancelled),
            guard = self.workspace_index_bootstrap.lock() => guard,
        };
        let status = self.workspace_index_status(workspace_root).await?;
        if status.status == "published" && !status.dirty {
            return Ok(None);
        }
        self.index_workspace_knowledge(workspace_root, false, cancellation, |_| {})
            .await
            .map(Some)
    }

    /// Returns index generation and freshness metadata for a workspace.
    ///
    /// Uses the prepared pool and refreshes the coalesced workspace usage marker.
    ///
    /// # Errors
    ///
    /// Returns `RagError` if the database lease is
    /// unavailable or status lookup fails.
    pub async fn workspace_index_status(
        &self,
        workspace_root: &std::path::Path,
    ) -> Result<crate::workspace_rag::IndexStatus, crate::workspace_rag::RagError> {
        let lease = self
            .checkout_read_database()
            .await
            .map_err(|error| crate::workspace_rag::RagError::InvalidConfig(error.to_string()))?;
        let database = lease.database().ok_or_else(|| {
            crate::workspace_rag::RagError::InvalidConfig("journal read lease is empty".into())
        })?;
        record_workspace_index_usage(database, workspace_root)?;
        crate::workspace_rag::get_index_status(database.connection(), workspace_root)
    }

    /// Searches indexed workspace knowledge using the requested filters.
    ///
    /// Hybrid vector retrieval is controlled by `hybrid`; this convenience
    /// method omits progress notifications.
    ///
    /// # Errors
    ///
    /// Returns `RagError` for index, lease, or search
    /// failures.
    pub async fn search_workspace_knowledge(
        &self,
        workspace_root: &std::path::Path,
        query: &str,
        filters: crate::workspace_rag::QueryFilters,
        hybrid: bool,
    ) -> Result<crate::workspace_rag::SearchResult, crate::workspace_rag::RagError> {
        self.search_workspace_knowledge_with_progress(
            workspace_root,
            query,
            filters,
            hybrid,
            |_| {},
        )
        .await
    }

    /// Searches indexed workspace knowledge and reports bounded retrieval progress.
    ///
    /// The callback runs on the blocking retrieval worker and must be `Send` and
    /// `'static`. Hybrid retrieval is opt-in.
    ///
    /// # Errors
    ///
    /// Returns `RagError` for lease, worker, or search
    /// failures.
    pub async fn search_workspace_knowledge_with_progress(
        &self,
        workspace_root: &std::path::Path,
        query: &str,
        filters: crate::workspace_rag::QueryFilters,
        hybrid: bool,
        progress: impl FnMut(crate::workspace_rag::RetrievalProgress) + Send + 'static,
    ) -> Result<crate::workspace_rag::SearchResult, crate::workspace_rag::RagError> {
        let database_pool = Arc::clone(&self.database_pool);
        let workspace_root = workspace_root.to_path_buf();
        let query = query.to_owned();
        tokio::task::spawn_blocking(move || {
            let mut database = database_pool.checkout().map_err(|error| {
                crate::workspace_rag::RagError::InvalidConfig(error.to_string())
            })?;
            let Some(database) = database.database_mut() else {
                return Err(crate::workspace_rag::RagError::InvalidConfig(
                    "workspace database lease is empty".into(),
                ));
            };
            record_workspace_index_usage(database, &workspace_root)?;
            crate::workspace_rag::search_workspace_with_progress(
                crate::workspace_rag::SearchWorkspaceInput {
                    connection: database.connection_mut(),
                    workspace_root: &workspace_root,
                    query: &query,
                    filters,
                    limits: &crate::workspace_rag::RetrievalLimits::default(),
                    hybrid: &crate::workspace_rag::HybridConfig {
                        enabled: hybrid,
                        ..Default::default()
                    },
                    loop_config: &crate::workspace_rag::LoopConfig::default(),
                    progress,
                },
            )
        })
        .await
        .map_err(|error| crate::workspace_rag::RagError::InvalidConfig(error.to_string()))?
    }

    /// Builds a bounded, citation-validated model context from search evidence.
    ///
    /// The current limits cap the context at 8,192 estimated tokens, 12 evidence
    /// blocks, and 32 citations before finalizing their workspace provenance.
    ///
    /// # Errors
    ///
    /// Returns `RagError` for database, evidence, or
    /// citation validation failures.
    pub async fn build_workspace_evidence_context(
        &self,
        workspace_root: &std::path::Path,
        search: &crate::workspace_rag::SearchResult,
    ) -> Result<crate::workspace_rag::ContextBuildResult, crate::workspace_rag::RagError> {
        let database = self.database.lock().await;
        record_workspace_index_usage(&database, workspace_root)?;
        let context = crate::workspace_rag::build_evidence_context(
            database.connection(),
            workspace_root,
            search,
            8_192,
            12,
            32,
        )?;
        crate::workspace_rag::finalize_citations(
            database.connection(),
            workspace_root,
            search,
            context,
        )
    }

    /// Revalidates citations in a previously built evidence context.
    ///
    /// Use this before exposing or dispatching the context after intermediate
    /// processing that may have changed its selected evidence.
    ///
    /// # Errors
    ///
    /// Returns `RagError` if evidence or citation
    /// provenance is invalid.
    pub async fn finalize_workspace_evidence_context(
        &self,
        workspace_root: &std::path::Path,
        search: &crate::workspace_rag::SearchResult,
        context: crate::workspace_rag::ContextBuildResult,
    ) -> Result<crate::workspace_rag::ContextBuildResult, crate::workspace_rag::RagError> {
        let database = self.database.lock().await;
        record_workspace_index_usage(&database, workspace_root)?;
        crate::workspace_rag::finalize_citations(
            database.connection(),
            workspace_root,
            search,
            context,
        )
    }

    /// Builds the opt-in hybrid vector index for a workspace.
    ///
    /// The operation runs on a blocking worker and observes the supplied
    /// cancellation token. Returns an optional status detail from the indexer.
    ///
    /// # Errors
    ///
    /// Returns `RagError` for database, worker, or index
    /// failures.
    pub async fn build_workspace_vector_index(
        &self,
        workspace_root: &std::path::Path,
        cancellation: &CancellationToken,
    ) -> Result<Option<String>, crate::workspace_rag::RagError> {
        let database_pool = Arc::clone(&self.database_pool);
        let workspace_root = workspace_root.to_path_buf();
        let cancellation = cancellation.clone();
        tokio::task::spawn_blocking(move || {
            let mut database = database_pool.checkout().map_err(|error| {
                crate::workspace_rag::RagError::InvalidConfig(error.to_string())
            })?;
            let Some(database) = database.database_mut() else {
                return Err(crate::workspace_rag::RagError::InvalidConfig(
                    "workspace database lease is empty".into(),
                ));
            };
            record_workspace_index_usage(database, &workspace_root)?;
            crate::workspace_rag::build_vector_index(
                database.connection_mut(),
                &workspace_root,
                &crate::workspace_rag::HybridConfig {
                    enabled: true,
                    ..Default::default()
                },
                || cancellation.is_cancelled(),
            )
        })
        .await
        .map_err(|error| crate::workspace_rag::RagError::InvalidConfig(error.to_string()))?
    }

    /// Verifies that a workspace document chunk still matches its indexed hash.
    ///
    /// This is a read-only provenance check; it does not rebuild the index.
    ///
    /// # Errors
    ///
    /// Returns `RagError` if the read lease or
    /// provenance query fails.
    pub async fn verify_workspace_document_provenance(
        &self,
        workspace_root: &std::path::Path,
        relative_path: &str,
        chunk_hash: &str,
    ) -> Result<bool, crate::workspace_rag::RagError> {
        let lease = self
            .checkout_read_database()
            .await
            .map_err(|error| crate::workspace_rag::RagError::InvalidConfig(error.to_string()))?;
        let database = lease.database().ok_or_else(|| {
            crate::workspace_rag::RagError::InvalidConfig("journal read lease is empty".into())
        })?;
        record_workspace_index_usage(database, workspace_root)?;
        crate::workspace_rag::verify_document_provenance(
            database.connection(),
            workspace_root,
            relative_path,
            chunk_hash,
        )
    }

    /// Атомарная запись `context_ledger` до model call.
    pub async fn record_context_ledger(
        &self,
        entry: &evohime_context_budget::ledger::ContextLedgerEntry,
    ) -> Result<(), StorageError> {
        let database = self.database.lock().await;
        let store = evohime_local_storage::context_ledger_store::ContextLedgerStore::new(
            database.connection(),
        )?;
        store.append(entry)
    }

    /// Фиксирует решения compaction/prune в append-only shadow graph до
    /// dispatch. На этом уровне ledger уже содержит идентичности исходных
    /// items, но не их raw payload; поэтому такие записи явно остаются
    /// `metadata_hash_only`, а не выдаются за полную реконструкцию.
    pub async fn record_context_shadowing(
        &self,
        request_id: &str,
        ledger: &evohime_context_budget::ledger::ContextLedgerEntry,
        source_refs: &[evohime_model_provenance::SourceRef],
    ) -> Result<(), StorageError> {
        let database = self.database.lock().await;
        let repository = evohime_local_storage::domains::receipts::ModelProvenanceRepository::new(
            database.connection(),
        );
        for compression in &ledger.compression {
            for original_id in &compression.source_ids {
                let shadow_id = format!("{request_id}:summary:{original_id}");
                repository
                    .append_shadow_original(
                        &evohime_local_storage::domains::receipts::ShadowOriginalRecord {
                            shadow_id,
                            ledger_id: ledger.id.clone(),
                            request_id: request_id.to_owned(),
                            original_kind: "compression".into(),
                            original_id: original_id.clone(),
                            operation: "summary".into(),
                            parent_shadow_id: None,
                            content_block_hash: None,
                            source_state: "metadata_hash_only".into(),
                            original_content_hash: None,
                            byte_len: 0,
                            created_at: task_memory::now_millis() as i64,
                        },
                        None,
                    )
                    .map_err(|error| StorageError::Context(error.to_string()))?;
            }
        }
        for dropped in &ledger.dropped_items {
            let shadow_id = format!("{request_id}:prune:{}", dropped.id);
            repository
                .append_shadow_original(
                    &evohime_local_storage::domains::receipts::ShadowOriginalRecord {
                        shadow_id,
                        ledger_id: ledger.id.clone(),
                        request_id: request_id.to_owned(),
                        original_kind: "dropped".into(),
                        original_id: dropped.id.clone(),
                        operation: "prune".into(),
                        parent_shadow_id: None,
                        content_block_hash: None,
                        source_state: "metadata_hash_only".into(),
                        original_content_hash: None,
                        byte_len: 0,
                        created_at: task_memory::now_millis() as i64,
                    },
                    None,
                )
                .map_err(|error| StorageError::Context(error.to_string()))?;
        }
        for shadow in repository
            .list_shadow_originals(request_id, 4096)
            .map_err(|error| StorageError::Context(error.to_string()))?
        {
            for (source_ref_ordinal, source_ref) in source_refs.iter().enumerate() {
                database
                    .connection()
                    .execute(
                        "INSERT OR IGNORE INTO context_shadow_source_refs(shadow_id,request_id,source_ref_ordinal,source_ordinal) SELECT ?1,?2,?3,ordinal FROM model_request_sources WHERE request_id=?2 AND source_ref_id=?4",
                        rusqlite::params![
                            shadow.shadow_id,
                            request_id,
                            source_ref_ordinal as i64,
                            source_ref.source_ref_id
                        ],
                    )
                    .map_err(StorageError::from)?;
            }
        }
        repository
            .compact_shadow_for_task(&ledger.task_id)
            .map_err(|error| StorageError::Context(error.to_string()))?;
        Ok(())
    }
}

#[cfg(test)]
mod workspace_index_bootstrap_tests {
    use super::*;

    #[test]
    fn startup_observer_reports_completed_storage_stages_in_order() {
        let directory = tempfile::tempdir().expect("temporary directory");
        let mut phases = Vec::new();
        let journal = EventJournal::open_with_startup_observer(
            directory.path().join("journal.db"),
            |phase, _| phases.push(phase),
        )
        .expect("journal");
        assert_eq!(
            phases,
            ["database_prepare", "settings_sync", "database_read_pool"]
        );
        drop(journal);
    }

    #[tokio::test]
    async fn separated_index_is_visible_to_new_pool_connections() {
        let directory = tempfile::tempdir().expect("temporary directory");
        let journal = EventJournal::open(directory.path().join("journal.db")).expect("journal");
        let guard = journal
            .database_pool
            .try_begin_maintenance()
            .expect("pool idle");
        {
            let mut database = journal.database.lock().await;
            database
                .separate_workspace_index()
                .expect("index separates");
            journal.database_pool.invalidate();
        }
        drop(guard);
        let lease = journal.checkout_read_database().await.expect("new reader");
        let database = lease.database().expect("reader exists");
        let attached: bool = database
            .connection()
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM pragma_database_list WHERE name='workspace_index')",
                [],
                |row| row.get(0),
            )
            .expect("attached databases queried");
        assert!(attached);
    }

    #[tokio::test]
    async fn restore_refuses_to_swap_while_a_reader_is_active() {
        let directory = tempfile::tempdir().expect("temporary directory");
        let journal = EventJournal::open(directory.path().join("journal.db")).expect("journal");
        let lease = journal
            .checkout_read_database()
            .await
            .expect("active reader");
        let safety = directory.path().join("safety.evohime");
        let error = journal
            .restore_database(
                directory.path().join("unused.evohime"),
                &safety,
                "test",
                |_| {},
            )
            .await
            .expect_err("restore must wait for readers");
        assert!(error.to_string().contains("idle readers"));
        assert!(!safety.exists());
        drop(lease);
    }

    #[tokio::test]
    async fn first_workspace_use_publishes_one_index_and_reuses_it() {
        let directory = tempfile::tempdir().expect("temporary workspace");
        std::fs::write(directory.path().join("README.md"), "workspace evidence")
            .expect("workspace file");
        let journal = EventJournal::open(directory.path().join("journal.db")).expect("journal");
        let cancellation = CancellationToken::new();

        let first = journal
            .ensure_workspace_indexed(directory.path(), &cancellation)
            .await
            .expect("bootstrap indexing succeeds");
        assert!(first.is_some());
        let second = journal
            .ensure_workspace_indexed(directory.path(), &cancellation)
            .await
            .expect("existing index is reused");
        assert!(second.is_none());
        let status = journal
            .workspace_index_status(directory.path())
            .await
            .expect("index status is available");
        assert_eq!(status.status, "published");
        assert!(status.generation.is_some());
        assert!(status.chunks > 0);
        let database = journal.database.lock().await;
        let last_used_at_ms: i64 = database
            .connection()
            .query_row(
                "SELECT last_used_at_ms FROM workspace_index_usage WHERE workspace_key = ?1",
                [&status.workspace_key],
                |row| row.get(0),
            )
            .expect("workspace index use is recorded");
        assert!(last_used_at_ms > 0);
    }
}
