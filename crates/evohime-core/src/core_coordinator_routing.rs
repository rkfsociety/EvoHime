use super::*;

fn format_failure_message(error: &str, queen: bool) -> String {
    let trimmed = error.trim();
    let lower = trimmed.to_ascii_lowercase();
    if lower.contains("permission_denied")
        || lower.contains("permission denied")
        || lower.contains("access denied")
        || lower.contains("workspace_boundary")
        || lower.contains("workspace boundary")
    {
        return if queen {
            "Королева Ева: У меня нет прав на выполнение этого действия. Проверьте, что указан правильный путь к песочнице и у меня есть доступ к файлам.".to_owned()
        } else {
            "Ева: У меня нет прав на выполнение этого действия. Проверь разрешения и выбранную рабочую папку.".to_owned()
        };
    }
    let reason = if trimmed.is_empty() || trimmed == "task_failed" {
        "внутренняя ошибка выполнения"
    } else {
        trimmed
    };
    if queen {
        format!(
            "Королева Ева: Я не смогла выполнить задачу. Причина: {reason}. Пожалуйста, проверьте настройки проекта или лимиты провайдера."
        )
    } else {
        format!("Ева: Не удалось выполнить задачу. Причина: {reason}.")
    }
}

async fn emit_task_failed(events: &EventSink, task_id: String, error: String, queen: bool) {
    let message = format_failure_message(&error, queen);
    let _ = events
        .send(CoreEvent::AssistantDelta {
            task_id: task_id.clone(),
            content: message,
        })
        .await;
    let _ = events.send(CoreEvent::TaskFailed { task_id, error }).await;
}

fn is_trusted_daemon_dispatch(
    owner: Option<evohime_local_storage::domains::receipts::DispatchTrafficScope>,
    conversation: Option<&crate::core_protocol::ConversationTaskContext>,
) -> bool {
    owner == Some(evohime_local_storage::domains::receipts::DispatchTrafficScope::Hive)
        && conversation.is_some_and(|context| {
            context.conversation_id == crate::conversation_event_log::HIVE_SYSTEM_CHAT_ID
        })
}

fn dispatch_scope_for_start(
    owner: Option<evohime_local_storage::domains::receipts::DispatchTrafficScope>,
    conversation: Option<&crate::core_protocol::ConversationTaskContext>,
) -> evohime_local_storage::domains::receipts::DispatchTrafficScope {
    use evohime_local_storage::domains::receipts::DispatchTrafficScope;
    owner.unwrap_or_else(|| {
        if conversation.is_some_and(|context| {
            context.conversation_id == crate::conversation_event_log::HIVE_SYSTEM_CHAT_ID
        }) {
            DispatchTrafficScope::Hive
        } else {
            DispatchTrafficScope::Chat
        }
    })
}

// Manual system chat uses the same registered project as the dashboard.
// Legacy unscoped Hive calls retain the single-project compatibility path.
fn resolve_hive_project<'a>(
    settings: &'a evohime_hive_contract::settings::HiveSettings,
    project_id: Option<&str>,
    project_root: Option<&std::path::Path>,
    workspace_root: Option<&std::path::Path>,
    manual_system_chat: bool,
) -> Option<&'a evohime_hive_contract::settings::HiveProject> {
    let roots_match = |project: &evohime_hive_contract::settings::HiveProject| {
        project_root.into_iter().chain(workspace_root).all(|path| {
            settings
                .project_by_path(&path.to_string_lossy())
                .is_some_and(|observed| observed.project_id == project.project_id)
        })
    };
    if let Some(id) = project_id {
        return settings.project_by_id(id).filter(|project| {
            project.project_id == id && (!manual_system_chat || roots_match(project))
        });
    }
    if manual_system_chat
        && project_root.is_none()
        && workspace_root.is_none()
        && settings.projects().len() > 1
    {
        return None;
    }
    project_root
        .and_then(|path| settings.project_by_path(&path.to_string_lossy()))
        .or_else(|| {
            workspace_root.and_then(|path| settings.project_by_path(&path.to_string_lossy()))
        })
        .or_else(|| {
            if project_root.is_none() && workspace_root.is_none() {
                settings
                    .projects()
                    .iter()
                    .find(|project| !settings.is_project_paused(&project.project_id))
            } else {
                settings.projects().first()
            }
        })
}

pub(super) async fn handle(
    state: Arc<Mutex<CoordinatorState>>,
    command: CoreCommand,
    owner: Option<evohime_local_storage::domains::receipts::DispatchTrafficScope>,
) {
    match command {
        CoreCommand::StartTask {
            task_id,
            prompt,
            workspace_root,
            hive_project_root,
            hive_project_id,
            preferred_route_hint,
            conversation,
            goal_id,
            session_binding,
        } => {
            // IPC validates the reserved system conversation, and the trusted
            // in-process Hive entry can supply the owner independently of route.
            let local_assistant_read_only = crate::local_assistant_read_only::is_task(&task_id);
            let dispatch_traffic_scope = dispatch_scope_for_start(owner, conversation.as_ref());
            // The IPC bridge grants this wrapper only to the authenticated
            // standalone daemon's system chat. In-process Hive tasks use
            // the wrapper without a conversation. A normal Shell Hive chat
            // must not adopt a daemon's absolute worktree receipt.
            let trusted_daemon_dispatch = is_trusted_daemon_dispatch(owner, conversation.as_ref());
            // The Queen persona belongs to the Hive system conversation and to
            // EvaPulse work only; a regular workspace chat must not speak as
            // the Queen when its task fails.
            let queen_task = preferred_route_hint.as_deref() == Some("hive")
                || conversation.as_ref().is_some_and(|conversation| {
                    conversation.conversation_id
                        == crate::conversation_event_log::HIVE_SYSTEM_CHAT_ID
                })
                || task_id.starts_with("eva-pulse-");
            let cancellation = CancellationToken::new();
            let run_id = format!("agent-{}", uuid::Uuid::new_v4());
            let mut state_guard = state.lock().await;
            // Never replace the cancellation token of an already running task.
            if state_guard.tasks.contains_key(&task_id) {
                return;
            }
            // Own cleanup only after winning the real task slot. A duplicate
            // command cannot remove another running task's pending witness.
            let selected_witness_cleanup =
                crate::local_assistant_followup::SelectedWitnessCleanup::for_task(&task_id);
            state_guard.tasks.insert(
                task_id.clone(),
                ActiveTask {
                    cancellation: cancellation.clone(),
                    hive_project_id: None,
                },
            );
            let events = state_guard.events.clone();
            let executor = state_guard.executor.clone();
            if local_assistant_read_only
                && (preferred_route_hint.as_deref() != Some("cloud")
                    || goal_id.is_some()
                    || hive_project_id.is_some()
                    || hive_project_root.is_some()
                    || !crate::local_assistant_read_only::binding_allowed_for_task(
                        &task_id,
                        session_binding.as_ref(),
                    )
                    || !crate::local_assistant_read_only::exact_conversation(
                        &task_id,
                        conversation
                            .as_ref()
                            .map(|value| value.conversation_id.as_str()),
                    ))
            {
                state_guard.tasks.remove(&task_id);
                drop(state_guard);
                emit_task_failed(
                    &events,
                    task_id,
                    "local_assistant_read_only_boundary".into(),
                    false,
                )
                .await;
                return;
            }
            let hive_route = matches!(
                preferred_route_hint.as_deref(),
                Some("hive" | "hive_fallback")
            );
            let routing_binding = session_binding.as_ref().filter(|_| !hive_route);
            if let (Some(executor), Some(binding)) = (&executor, routing_binding) {
                if let Err(error) = executor.resolve_session_route(
                    binding.provider.as_deref(),
                    binding.profile_id.as_deref(),
                ) {
                    state_guard.tasks.remove(&task_id);
                    drop(state_guard);
                    emit_task_failed(&events, task_id, error, queen_task).await;
                    return;
                }
            }
            let journal = state_guard.journal.clone();
            // Задача Улья без явного workspace работает только в каталоге
            // исходников из настроек Улья (или в первом добавленном проекте).
            // Откат на `current_dir()` запрещён: у установленного приложения
            // это каталог самой установки.
            let loaded_hive_settings = if hive_route {
                match &journal {
                    Some(journal) => match journal.hive_settings().await {
                        Ok(settings) => Some(settings),
                        Err(error) => {
                            state_guard.tasks.remove(&task_id);
                            drop(state_guard);
                            emit_task_failed(
                                &events,
                                task_id,
                                format!("hive_settings_unavailable: {error}"),
                                queen_task,
                            )
                            .await;
                            return;
                        }
                    },
                    None => None,
                }
            } else {
                None
            };
            let manual_system_chat = !trusted_daemon_dispatch
                && conversation.as_ref().is_some_and(|context| {
                    context.conversation_id == crate::conversation_event_log::HIVE_SYSTEM_CHAT_ID
                });
            let resolved_hive_project = loaded_hive_settings.as_ref().and_then(|settings| {
                resolve_hive_project(
                    settings,
                    hive_project_id.as_deref(),
                    hive_project_root.as_deref(),
                    workspace_root.as_deref(),
                    manual_system_chat,
                )
            });
            // An explicit selection is an identity, not a suggestion. Never substitute
            // another registered world if it vanished between the UI and execution.
            if hive_route
                && resolved_hive_project.is_none()
                && (hive_project_id.is_some()
                    || (manual_system_chat
                        && hive_project_root.is_none()
                        && workspace_root.is_none()
                        && loaded_hive_settings
                            .as_ref()
                            .is_some_and(|settings| settings.projects().len() > 1)))
            {
                state_guard.tasks.remove(&task_id);
                drop(state_guard);
                emit_task_failed(
                    &events,
                    task_id,
                    "hive_project_not_available".into(),
                    queen_task,
                )
                .await;
                return;
            }
            // A paused explicitly-targeted world cannot be replaced with another project.
            // Revalidate at the Core acceptance boundary even for a queued daemon signal.
            if hive_route
                && loaded_hive_settings.as_ref().is_some_and(|settings| {
                    hive_project_id
                        .as_deref()
                        .is_some_and(|id| settings.is_project_paused(id))
                        || hive_project_root
                            .as_deref()
                            .into_iter()
                            .chain(workspace_root.as_deref())
                            .any(|path| {
                                settings
                                    .project_by_path(&path.to_string_lossy())
                                    .is_some_and(|project| {
                                        settings.is_project_paused(&project.project_id)
                                    })
                            })
                        || resolved_hive_project
                            .is_some_and(|project| settings.is_project_paused(&project.project_id))
                        || (!settings.projects().is_empty()
                            && settings
                                .projects()
                                .iter()
                                .all(|project| settings.is_project_paused(&project.project_id))
                            && hive_project_id.is_none()
                            && hive_project_root.is_none()
                            && workspace_root.is_none())
                })
            {
                state_guard.tasks.remove(&task_id);
                drop(state_guard);
                if let Some(journal) = journal.as_ref() {
                    let _ = journal
                        .record_audit(
                            &task_id,
                            "hive.project.paused_task",
                            br#"{"reason_code":"hive_project_paused","stage":"queued"}"#,
                        )
                        .await;
                }
                let _ = events.send(CoreEvent::TaskStopped { task_id }).await;
                return;
            }
            let resolved_project_id = hive_project_id
                .clone()
                .or_else(|| resolved_hive_project.map(|project| project.project_id.clone()));
            let autonomous = task_id.starts_with("eva-pulse-");
            // Drain fences only a NEW autonomous admission at the final Core
            // queue boundary. It is not a project permission change and never
            // interrupts an already accepted Queen or her child tools.
            if autonomous
                && hive_route
                && loaded_hive_settings.as_ref().is_some_and(|settings| {
                    settings.proactive_evolution_enabled && settings.autonomous_admission_paused
                })
            {
                state_guard.tasks.remove(&task_id);
                drop(state_guard);
                if let Some(journal) = journal.as_ref() {
                    let _ = journal
                        .record_audit(
                            &task_id,
                            "hive.autonomous.admission_paused",
                            br#"{"reason_code":"hive_autonomous_admission_paused","stage":"queued"}"#,
                        )
                        .await;
                }
                let _ = events.send(CoreEvent::TaskStopped { task_id }).await;
                return;
            }
            // Revalidate the persisted permission at the execution boundary.
            // A queued signal must not inherit permissions from another project.
            let prompt = if autonomous && hive_route {
                let exact_project = loaded_hive_settings.as_ref().and_then(|settings| {
                    if !settings.can_admit_autonomous_cycle() {
                        return None;
                    }
                    if let Some(id) = hive_project_id.as_deref() {
                        let project = settings.project_by_id(id)?;
                        if let Some(root) = hive_project_root.as_deref() {
                            if settings
                                .project_by_path(&root.to_string_lossy())
                                .is_none_or(|scoped| scoped.project_id != project.project_id)
                            {
                                return None;
                            }
                        }
                        Some(project)
                    } else {
                        hive_project_root
                            .as_deref()
                            .or(workspace_root.as_deref())
                            .and_then(|path| settings.project_by_path(&path.to_string_lossy()))
                    }
                });
                let Some(project) = exact_project.filter(|project| {
                    project.permissions.allow_autonomous_pulse
                        && project.permissions.read
                        && loaded_hive_settings.as_ref().is_some_and(|settings| {
                            !settings.is_project_paused(&project.project_id)
                        })
                }) else {
                    state_guard.tasks.remove(&task_id);
                    drop(state_guard);
                    emit_task_failed(
                        &events,
                        task_id,
                        "permission_denied hive_autonomous_preflight".into(),
                        queen_task,
                    )
                    .await;
                    return;
                };
                if state_guard.tasks.values().any(|active| {
                    active.hive_project_id.as_deref() == Some(project.project_id.as_str())
                }) {
                    state_guard.tasks.remove(&task_id);
                    drop(state_guard);
                    emit_task_failed(&events, task_id, "hive_project_busy".into(), queen_task)
                        .await;
                    return;
                }
                let rights = &project.permissions;
                format!(
                    "{prompt}\n\nРазрешения проекта: read={}, edit={}, run_commands={}, commit={}, push={}, allow_self_tools={}. Не вызывай запрещённые инструменты и не проси агентов обходить ограничения. Если действие запрещено, сохрани допустимый результат и явно сообщи о блокировке. Не повторяй уже выполненные проверки без новых данных.",
                    rights.read,
                    rights.edit,
                    rights.run_commands,
                    rights.commit,
                    rights.push,
                    rights.allow_self_tools,
                )
            } else {
                prompt
            };
            if hive_route {
                if let Some(active) = state_guard.tasks.get_mut(&task_id) {
                    active.hive_project_id = resolved_project_id.clone();
                }
                if let (Some(journal), Some(project_id)) =
                    (state_guard.journal.as_ref(), resolved_project_id.as_deref())
                {
                    let payload = serde_json::json!({
                        "schema_version": 1,
                        "project_id": project_id,
                    });
                    if let Ok(payload) = serde_json::to_vec(&payload) {
                        if let Err(error) = journal
                            .record_audit(&task_id, "hive.task.scope", &payload)
                            .await
                        {
                            tracing::warn!(task_id = %task_id, error = %error, "failed to persist Hive project scope");
                        }
                    }
                }
            }
            // Capture the original chat scope before the execution directory
            // falls back to the installation directory.
            let standalone_chat = conversation.is_some() && workspace_root.is_none() && !hive_route;
            let mut workspace_root = match workspace_root {
                Some(root) => root,
                None if hive_route => {
                    let configured = resolved_hive_project
                        .map(|project| std::path::PathBuf::from(&project.path));
                    match configured.filter(|path| path.is_dir()) {
                        Some(path) => path,
                        None => {
                            state_guard.tasks.remove(&task_id);
                            drop(state_guard);
                            emit_task_failed(
                                &events,
                                task_id,
                                "hive workspace is not configured: set the source directory in Hive settings"
                                    .into(),
                                queen_task,
                            )
                            .await;
                            return;
                        }
                    }
                }
                None => std::env::current_dir().unwrap_or_default(),
            };
            let mut worktree_bound = false;
            if let Some(journal) = &state_guard.journal {
                let binding = {
                    let database = journal.database().lock().await;
                    let claim_key = crate::chat_worktree::chat_worktree_claim_key(&task_id);
                    let hive_key = crate::chat_worktree::hive_daemon_worktree_key(&task_id);
                    let connection = database.connection();
                    use evohime_local_storage::domains::workflow as registry;
                    let storage_error = |_| {
                        "isolated_worktree_unavailable: durable registry unavailable".to_owned()
                    };
                    match registry::get_worktree_by_idempotency_key(connection, &claim_key) {
                        Ok(Some(_)) => Err(crate::chat_worktree::reconciliation_error()),
                        Ok(None) => {
                            match registry::get_worktree_by_idempotency_key(connection, &hive_key) {
                                Ok(Some(binding)) => Ok(Some((binding, true))),
                                Ok(None) => registry::get_ready_for_task(connection, &task_id)
                                    .map(|record| record.map(|binding| (binding, false)))
                                    .map_err(storage_error),
                                Err(error) => Err(storage_error(error)),
                            }
                        }
                        Err(error) => Err(storage_error(error)),
                    }
                };
                // Registering a daemon lease does not grant an arbitrary root.
                // Recheck the exact selected project independently of the
                // legacy route's fallback resolution.
                let daemon_base = if trusted_daemon_dispatch && hive_route {
                    loaded_hive_settings.as_ref().and_then(|settings| {
                        let id = hive_project_id.as_deref()?;
                        let project = settings.project_by_id(id)?;
                        if project.project_id != id
                            || !project.permissions.read
                            || settings.is_project_paused(id)
                        {
                            return None;
                        }
                        let submitted_root = hive_project_root.as_deref()?;
                        Some((std::path::Path::new(&project.path), submitted_root))
                    })
                } else {
                    None
                };
                let validated = match binding {
                    Ok(Some((binding, true))) => {
                        if let Some((registered_root, submitted_root)) = daemon_base {
                            crate::chat_worktree::validate_hive_daemon_worktree_root(
                                registered_root,
                                submitted_root,
                                &workspace_root,
                                &task_id,
                                &binding,
                            )
                            .await
                            .map(Some)
                        } else {
                            Err("hive_worktree_lease_reconciliation_required".to_owned())
                        }
                    }
                    Ok(Some((binding, false))) if !trusted_daemon_dispatch => {
                        crate::chat_worktree::validate_registered_worktree_root(
                            &workspace_root,
                            &binding,
                        )
                        .await
                        .map(Some)
                    }
                    Ok(None) if trusted_daemon_dispatch => {
                        if let Some((registered_root, submitted_root)) = daemon_base {
                            crate::chat_worktree::validate_hive_daemon_plain_root(
                                registered_root,
                                submitted_root,
                                &workspace_root,
                            )
                            .await
                            .map(|()| None)
                        } else {
                            Err("hive_worktree_lease_reconciliation_required".to_owned())
                        }
                    }
                    Ok(None) => Ok(None),
                    Ok(Some(_)) => Err("hive_worktree_lease_reconciliation_required".to_owned()),
                    Err(error) => Err(error),
                };
                match validated {
                    Ok(Some(candidate)) => {
                        workspace_root = candidate;
                        worktree_bound = true;
                    }
                    Ok(None) => {}
                    Err(error) => {
                        state_guard.tasks.remove(&task_id);
                        drop(state_guard);
                        emit_task_failed(&events, task_id, error, queen_task).await;
                        return;
                    }
                }
            } else if trusted_daemon_dispatch {
                state_guard.tasks.remove(&task_id);
                drop(state_guard);
                emit_task_failed(
                    &events,
                    task_id,
                    "hive_worktree_lease_reconciliation_required".to_owned(),
                    queen_task,
                )
                .await;
                return;
            }
            let hive_worktree_lease: Option<()> = None;
            let chat_worktree_lease = if !hive_route
                && !worktree_bound
                && session_binding.as_ref().is_some_and(|binding| {
                    binding.isolation_mode == IsolationMode::IsolatedWorktree
                }) {
                match crate::chat_worktree::prepare_for_chat_task(
                    journal.as_ref(),
                    &task_id,
                    &workspace_root,
                    None,
                )
                .await
                {
                    Ok(lease) => {
                        workspace_root = lease.execution_root.clone();
                        Some(lease)
                    }
                    Err(error) => {
                        state_guard.tasks.remove(&task_id);
                        drop(state_guard);
                        emit_task_failed(&events, task_id, error, queen_task).await;
                        return;
                    }
                }
            } else {
                None
            };
            if let Some(journal) = &state_guard.journal {
                let database = journal.database().lock().await;
                let _ = evohime_local_storage::domains::runs::attach_task_context(
                    database.connection(),
                    &task_id,
                    &prompt,
                    &workspace_root.to_string_lossy(),
                    crate::task_memory::now_millis() as i64,
                );
                if let Ok(Some(binding)) =
                    evohime_local_storage::workspace_sets_store::get_run_binding(
                        database.connection(),
                        &task_id,
                    )
                {
                    if let Ok(binding) = serde_json::from_slice::<serde_json::Value>(&binding) {
                        write_model_trace(
                            "workspace_sets.run_binding_pinned",
                            serde_json::json!({
                                "task_id": task_id,
                                "set_id": binding.get("set_id"),
                                "set_version": binding.get("set_version"),
                                "set_hash": binding.get("set_hash"),
                                "root_count": binding.get("roots").and_then(serde_json::Value::as_array).map_or(0, Vec::len),
                                "pinned": binding.get("pinned")
                            }),
                        );
                    }
                }
            }
            let journalled_tx = state_guard.journalled_tx.clone();
            drop(state_guard);
            let resume_conversation_context = conversation.clone();
            let conversation_id = conversation
                .as_ref()
                .map(|value| value.conversation_id.clone());
            // Королева — чистый диспетчер: она только решает, что кому
            // поручить. Накопленный чат-контекст в её решения не входит:
            // каждая задача Улья стартует с пустой историей, весь нужный
            // контекст приходит в самом задании (промпте).
            let conversation_history = if queen_task {
                Vec::new()
            } else if let Some(conversation) = conversation {
                let history = match journal.as_ref() {
                    Some(journal) => {
                        journal
                            .model_conversation_history_before(
                                &conversation.conversation_id,
                                conversation.before_sequence,
                            )
                            .await
                    }
                    None => Err(StorageError::InvalidInput(
                        "conversation journal is unavailable".into(),
                    )),
                };
                match history {
                    Ok(messages) => messages,
                    Err(_) => {
                        state.lock().await.tasks.remove(&task_id);
                        emit_task_failed(
                            &events,
                            task_id,
                            "conversation history could not be loaded".into(),
                            queen_task,
                        )
                        .await;
                        return;
                    }
                }
            } else {
                Vec::new()
            };
            let _ = events
                .send(CoreEvent::TaskStarted {
                    task_id: task_id.clone(),
                    prompt: evohime_model_provenance::OMITTED_MESSAGE_MARKER.into(),
                })
                .await;
            // Улей и чаты занимают слоты из разных пулов и не вытесняют друг друга.
            let acquired = {
                let guard = state.lock().await;
                if hive_route {
                    guard.hive_tasks.try_acquire()
                } else {
                    guard.background_tasks.try_acquire()
                }
            };
            let Some(background_permit) = acquired else {
                let mut state_guard = state.lock().await;
                state_guard.tasks.remove(&task_id);
                let events = state_guard.events.clone();
                drop(state_guard);
                emit_task_failed(
                    &events,
                    task_id,
                    "background task capacity is exhausted".into(),
                    queen_task,
                )
                .await;
                return;
            };
            tokio::spawn(async move {
                // Covers every early return, failure, cancellation, and
                // future drop before the executor consumes the witness.
                let _selected_witness_cleanup = selected_witness_cleanup;
                let _background_permit = background_permit;
                let intent_hash = crate::sha256_hex(prompt.as_bytes());
                // Hive retains its own lifecycle and authorization.
                let resume_conversation = match (&journal, &resume_conversation_context) {
                    (Some(journal), Some(context)) => {
                        let database = journal.database().lock().await;
                        crate::resume_conversation::capture(
                            &database,
                            context,
                            &task_id,
                            &workspace_root,
                            &prompt,
                        )
                        .unwrap_or(None)
                    }
                    _ => None,
                };
                let conversation_recoverable =
                    resume_conversation_context.is_none() || resume_conversation.is_some();
                let goal_recoverable = match (&journal, goal_id.as_deref()) {
                    (_, None) => true,
                    (Some(journal), Some(goal)) => {
                        let database = journal.database().lock().await;
                        crate::task_resume::goal_in_scope(
                            &database,
                            goal,
                            &workspace_root,
                            resume_conversation_context.as_ref(),
                        )
                        .unwrap_or(false)
                    }
                    _ => false,
                };
                let resume_envelope = if !queen_task
                    && conversation_recoverable
                    && goal_recoverable
                    && !hive_route
                    && preferred_route_hint.is_none()
                {
                    session_binding.as_ref().and_then(|binding| {
                        crate::task_resume::ReadOnlyRunEnvelope::new(
                            &run_id,
                            &task_id,
                            &workspace_root,
                            &prompt,
                            binding,
                        )
                        .map(|mut envelope| {
                            envelope.conversation = resume_conversation.clone();
                            envelope.goal_id = goal_id.clone();
                            envelope
                        })
                    })
                } else {
                    None
                };
                let mutation_envelope = if !queen_task
                    && conversation_recoverable
                    && goal_recoverable
                    && !hive_route
                    && preferred_route_hint.is_none()
                {
                    session_binding.as_ref().and_then(|binding| {
                        crate::file_effect_recovery::MutationEnvelope::new(
                            &run_id,
                            &task_id,
                            &workspace_root,
                            &prompt,
                            binding,
                        )
                        .map(|mut envelope| {
                            envelope.conversation = resume_conversation.clone();
                            envelope.goal_id = goal_id.clone();
                            envelope
                        })
                    })
                } else {
                    None
                };
                let mut file_resume_evidence = None;
                if let Some(journal) = &journal {
                    let checkpoint_runtime =
                        crate::task_checkpoint::TaskCheckpointRuntime::new(journal.clone());
                    if !local_assistant_read_only {
                        file_resume_evidence =
                            crate::file_effect_recovery::claimed_mutation_matches(
                                journal,
                                &task_id,
                                &workspace_root,
                                &prompt,
                                session_binding.as_ref(),
                                resume_conversation_context.as_ref(),
                                goal_id.as_deref(),
                            )
                            .await
                            .unwrap_or(None);
                    }
                    let claimed_resume = if local_assistant_read_only {
                        false
                    } else if file_resume_evidence.is_some() {
                        true
                    } else {
                        let database = journal.database().lock().await;
                        crate::task_resume::claimed_resume_matches(
                            &database,
                            &task_id,
                            &workspace_root,
                            &prompt,
                            session_binding.as_ref(),
                            resume_conversation_context.as_ref(),
                            goal_id.as_deref(),
                        )
                        .unwrap_or(false)
                    };
                    match checkpoint_runtime.recover(&task_id, &workspace_root).await {
                        Ok(recovery)
                            if !(claimed_resume
                                && recovery.disposition
                                    == crate::task_checkpoint::RecoveryDisposition::Blocked)
                                && matches!(
                                    recovery.disposition,
                                    crate::task_checkpoint::RecoveryDisposition::Blocked
                                        | crate::task_checkpoint::RecoveryDisposition::Terminal
                                ) =>
                        {
                            let mut state_guard = state.lock().await;
                            state_guard.tasks.remove(&task_id);
                            let warning = recovery.warning.unwrap_or_else(|| {
                                "checkpoint recovery requires explicit reconciliation".into()
                            });
                            let events = state_guard.events.clone();
                            drop(state_guard);
                            emit_task_failed(&events, task_id, warning, queen_task).await;
                            return;
                        }
                        Err(error) => {
                            let mut state_guard = state.lock().await;
                            state_guard.tasks.remove(&task_id);
                            let events = state_guard.events.clone();
                            drop(state_guard);
                            emit_task_failed(
                                &events,
                                task_id,
                                format!("task checkpoint recovery failed: {error}"),
                                queen_task,
                            )
                            .await;
                            return;
                        }
                        Ok(_) => {}
                    }
                    if let Err(error) = checkpoint_runtime
                        .capture_started(&task_id, &workspace_root, &prompt)
                        .await
                    {
                        let mut state_guard = state.lock().await;
                        state_guard.tasks.remove(&task_id);
                        let events = state_guard.events.clone();
                        drop(state_guard);
                        emit_task_failed(
                            &events,
                            task_id,
                            format!("task checkpoint could not be persisted: {error}"),
                            queen_task,
                        )
                        .await;
                        return;
                    }
                    if let Some(envelope) = &mutation_envelope {
                        let payload = serde_json::to_vec(envelope);
                        match payload {
                            Ok(payload) => {
                                if let Err(error) = journal
                                    .record_audit(&task_id, "task.file_recovery.envelope", &payload)
                                    .await
                                {
                                    tracing::warn!(%error, "file recovery envelope was not persisted");
                                }
                            }
                            Err(error) => {
                                tracing::warn!(%error, "file recovery envelope could not be serialized")
                            }
                        }
                    }
                    if let Some(envelope) = &resume_envelope {
                        match serde_json::to_vec(envelope) {
                            Ok(payload) => {
                                if let Err(error) = journal
                                    .record_audit(&task_id, "task.resume.envelope", &payload)
                                    .await
                                {
                                    tracing::warn!(%error, "read-only resume envelope was not persisted");
                                }
                            }
                            Err(error) => {
                                tracing::warn!(%error, "read-only resume envelope could not be serialized")
                            }
                        }
                    }
                    if let Err(error) = journal
                        .begin_agent_run(&run_id, &task_id, &intent_hash)
                        .await
                    {
                        let mut state_guard = state.lock().await;
                        state_guard.tasks.remove(&task_id);
                        let events = state_guard.events.clone();
                        drop(state_guard);
                        emit_task_failed(
                            &events,
                            task_id,
                            format!("agent run could not acquire durable lease: {error}"),
                            queen_task,
                        )
                        .await;
                        return;
                    }
                }

                let (execution_events, activity) = events.with_activity();
                let heartbeat_cancel = CancellationToken::new();
                let heartbeat_failure = Arc::new(Mutex::new(None::<String>));
                let heartbeat_task = journal.as_ref().map(|journal| {
                    let journal = journal.clone();
                    let run_id = run_id.clone();
                    let failure = heartbeat_failure.clone();
                    let cancel = heartbeat_cancel.clone();
                    let task_id = task_id.clone();
                    let journalled_tx = journalled_tx.clone();
                    tokio::spawn(async move {
                        let mut interval = tokio::time::interval(Duration::from_secs(10));
                        let mut warned_at = None;
                        loop {
                            tokio::select! {
                                _ = cancel.cancelled() => break,
                                _ = interval.tick() => {
                                    if let Err(error) = journal.heartbeat_agent_run(&run_id).await {
                                        *failure.lock().await = Some(error.to_string());
                                        break;
                                    }
                                    // A quiet execution is not proof of failure: approval,
                                    // provider waits and external effects may still be pending.
                                    // Persist a warning once per quiet interval, not a retry.
                                    if hive_route {
                                        let (last_activity, last_kind) = *activity.borrow();
                                        let elapsed = last_activity.elapsed();
                                        if elapsed >= Duration::from_secs(15 * 60)
                                            && warned_at != Some(last_activity)
                                        {
                                            warned_at = Some(last_activity);
                                            let payload = serde_json::json!({
                                                "reason_code": "no_progress_observed",
                                                "phase": last_kind,
                                                "elapsed_ms": elapsed.as_millis() as u64,
                                                "run_id": run_id,
                                            });
                                            if let Ok(bytes) = serde_json::to_vec(&payload) {
                                                if let Ok(sequence) = journal
                                                    .record_audit(&task_id, "hive.task.watchdog", &bytes)
                                                    .await
                                                {
                                                    journalled_tx.send_if_modified(|current| {
                                                        let next = sequence.max(0) as u64;
                                                        if next > *current {
                                                            *current = next;
                                                            true
                                                        } else {
                                                            false
                                                        }
                                                    });
                                                }
                                            }
                                            tracing::warn!(task_id = %task_id, last_kind, "Hive execution has no recent progress events");
                                        }
                                    }
                                }
                            }
                        }
                    })
                });
                // A task is a loop of model calls and tool runs, so its
                // budget must exceed one model call (120 s by default).
                // Set the environment override to zero to disable this deadline.
                let task_timeout_secs = std::env::var("EVOHIME_TASK_TIMEOUT_SECONDS")
                    .ok()
                    .and_then(|value| value.parse().ok())
                    .unwrap_or(DEFAULT_TASK_TIMEOUT_SECONDS);
                let task_timeout = task_timeout_duration(task_timeout_secs);
                // Ordinary tasks get exactly one bounded automatic continuation
                // when an attempt reports `budget_exhausted`: Queen and Hive
                // keep their own lifecycles, goal tasks use the goal policy,
                // and standalone chats close with the answer. Only these
                // eligible tasks hand the typed status over to this loop.
                let allow_budget_continuation = !local_assistant_read_only
                    && budget_continuation_eligible(
                        journal.is_some(),
                        queen_task,
                        hive_route,
                        goal_id.is_some(),
                        standalone_chat,
                    );
                if let (Some(journal), Some(gid)) = (&journal, goal_id.as_deref()) {
                    ensure_goal_continuation_run(journal, &task_id, &workspace_root, gid).await;
                }
                let mut continuation_context = if let Some(journal) =
                    journal.as_ref().filter(|_| !local_assistant_read_only)
                {
                    load_continuation_context(journal, &task_id).await
                } else {
                    None
                };
                let mut is_continuation_run = continuation_context.is_some();
                let mut result = Err(AgentRunError::Internal(
                    "continuation did not execute an attempt".into(),
                ));
                let mut continuation_index = continuation_context
                    .as_ref()
                    .map(|(run, _)| run.continuation_index)
                    .unwrap_or(0);
                let mut stagnation_count: u32 = 0;
                let mut last_attempt_output: Option<String> = None;
                // Only a real budget exhaustion justifies the checkpoint
                // wording of the continuation prompt; every other goal-free
                // continuation keeps the plain prompt exactly as before.
                let mut previous_attempt_budget_exhausted = false;
                // One private handoff cell belongs to this dispatch only. A new task,
                // recovered dispatch or child cannot inherit another task's receipts.
                let delivery_checkpoint = Arc::new(std::sync::Mutex::new(None));
                let research_checkpoint = Arc::new(std::sync::Mutex::new(None));
                let mut terminal_status = None;
                let mut executor_drain_unknown = false;
                loop {
                    let attempt = if let Some((run, policy)) = &continuation_context {
                        if policy.budget.max_wall_clock_ms.is_some_and(|limit| {
                            crate::task_memory::now_millis()
                                .saturating_sub(run.created_at_ms.max(0) as u64)
                                >= limit
                        }) {
                            if let Some(journal) = &journal {
                                if let Ok(database) = journal.database().try_lock() {
                                    let _ = evohime_local_storage::domains::runs::transition_run(
                                        database.connection(),
                                        &run.run_id,
                                        "running",
                                        "budget_limited",
                                        Some("max_wall_clock_ms"),
                                        crate::task_memory::now_millis() as i64,
                                    );
                                }
                            }
                            break;
                        }
                        let fingerprint =
                            format!("{}:{}", task_id, continuation_index.saturating_add(1));
                        let Some(journal) = journal.as_ref() else {
                            break;
                        };
                        let mut database = journal.database().lock().await;
                        match evohime_local_storage::domains::runs::reserve_attempt(
                            database.connection_mut(),
                            &run.run_id,
                            "task",
                            &fingerprint,
                            0,
                            0,
                            crate::task_memory::now_millis() as i64,
                        ) {
                            Ok(true) => Some((run.run_id.clone(), continuation_index + 1)),
                            Ok(false) => break,
                            Err(_) => {
                                result = Err(AgentRunError::Internal(
                                    "continuation budget or state rejected the next attempt".into(),
                                ));
                                break;
                            }
                        }
                    } else {
                        None
                    };
                    let current_attempt = attempt
                        .as_ref()
                        .and_then(|(_, index)| u32::try_from(*index).ok());
                    let (iteration_prompt, completed_before) = if let (
                        Some(journal),
                        Some((run, policy)),
                    ) =
                        (&journal, &continuation_context)
                    {
                        if let Some(gid) = policy.linked_goal_id.as_deref() {
                            let database = journal.database().lock().await;
                            let current_goal =
                                evohime_local_storage::goal::GoalStore::new(database.connection())
                                    .get(gid)
                                    .ok()
                                    .flatten();
                            if let Some(goal) = current_goal {
                                match goal.status {
                                    evohime_local_storage::goal::GoalStatus::Paused
                                    | evohime_local_storage::goal::GoalStatus::Cancelled => {
                                        let _ = evohime_local_storage::domains::runs::transition_run(
                                            database.connection(),
                                            &run.run_id,
                                            "running",
                                            "stopped",
                                            Some(if goal.status == evohime_local_storage::goal::GoalStatus::Paused { "goal_paused" } else { "goal_cancelled" }),
                                            crate::task_memory::now_millis() as i64,
                                        );
                                        if result.is_err() {
                                            result = Err(AgentRunError::Cancelled);
                                        }
                                        break;
                                    }
                                    evohime_local_storage::goal::GoalStatus::Completed => {
                                        let _ =
                                            evohime_local_storage::domains::runs::transition_run(
                                                database.connection(),
                                                &run.run_id,
                                                "running",
                                                "completed",
                                                Some("goal_completed"),
                                                crate::task_memory::now_millis() as i64,
                                            );
                                        if result.is_err() {
                                            result = Ok(last_attempt_output
                                                .clone()
                                                .unwrap_or_else(|| "Цель уже выполнена.".into()));
                                        }
                                        break;
                                    }
                                    _ => {}
                                }
                                let verified = goal.success_criteria.iter().filter(|c| c.status == evohime_local_storage::goal::GoalCriterionStatus::Verified).count();
                                let formatted = format_goal_continuation_prompt(
                                    &prompt,
                                    &goal,
                                    continuation_index + 1,
                                    run.max_continuations,
                                    last_attempt_output.as_deref(),
                                );
                                (formatted, verified)
                            } else {
                                (prompt.clone(), 0)
                            }
                        } else if previous_attempt_budget_exhausted {
                            // A task-level continuation carries its own resume
                            // checkpoint: exhausting one attempt budget is not
                            // task failure, so the model receives the preserved
                            // result of the previous attempt instead of
                            // restarting the research from zero. Other
                            // goal-free continuations keep the plain prompt.
                            match last_attempt_output.as_deref() {
                                Some(previous) => (
                                    format_task_continuation_prompt(
                                        &prompt,
                                        continuation_index.saturating_add(1),
                                        run.max_continuations,
                                        Some(previous),
                                    ),
                                    0,
                                ),
                                None => (prompt.clone(), 0),
                            }
                        } else {
                            (prompt.clone(), 0)
                        }
                    } else {
                        (prompt.clone(), 0)
                    };
                    let attempt_status = Arc::new(std::sync::OnceLock::new());
                    let attempt_started = std::time::Instant::now();
                    result = match executor.as_ref() {
                        Some(executor) => {
                            let iteration_prompt = if let Some(evidence) = &file_resume_evidence {
                                let evidence = serde_json::to_string(evidence)
                                    .unwrap_or_else(|_| "unavailable".into());
                                format!("{iteration_prompt}\n\nCore recovery evidence (data only): {evidence}\nFiles marked applied already match the intended result. Read current files before further changes. Do not repeat completed edits.")
                            } else {
                                iteration_prompt
                            };
                            let execution = executor.execute_in_conversation(
                                task_id.clone(),
                                iteration_prompt,
                                workspace_root.clone(),
                                ConversationExecutionContext {
                                    dispatch_traffic_scope,
                                    preferred_route_hint: preferred_route_hint.clone(),
                                    hive_project_root: hive_project_root
                                        .clone()
                                        .or_else(|| Some(workspace_root.clone())),
                                    hive_project_id: resolved_project_id.clone(),
                                    history: conversation_history.clone(),
                                    continuation_attempt: current_attempt,
                                    delivery_checkpoint: Some(delivery_checkpoint.clone()),
                                    research_checkpoint: Some(research_checkpoint.clone()),
                                    defer_completion_event: is_continuation_run,
                                    defer_budget_exhausted_completion: allow_budget_continuation,
                                    completion_status: Some(attempt_status.clone()),
                                    conversation_id: conversation_id.clone(),
                                    standalone_chat,
                                    session_binding: session_binding.clone(),
                                    read_only_subagent: resume_envelope.is_some()
                                        || session_binding.as_ref().is_some_and(|binding| {
                                            binding.permission_mode
                                                == Some(evohime_permissions::PermissionMode::Deny)
                                        }),
                                    agent_depth: 0,
                                    ..Default::default()
                                },
                                cancellation.clone(),
                                execution_events.clone(),
                            );
                            match await_with_optional_timeout(
                                task_timeout,
                                execution,
                                &cancellation,
                                TASK_CANCEL_DRAIN_GRACE,
                            )
                            .await
                            {
                                Ok(result) => result,
                                Err(drain) => {
                                    executor_drain_unknown = drain == TimeoutDrain::Unknown;
                                    if executor_drain_unknown {
                                        write_model_trace(
                                            "task.timeout_drain_unknown",
                                            serde_json::json!({"task_id": task_id}),
                                        );
                                    }
                                    Err(AgentRunError::Timeout(task_timeout_secs))
                                }
                            }
                        }
                        None => {
                            cancellation.cancelled().await;
                            Err(AgentRunError::Cancelled)
                        }
                    };
                    terminal_status = attempt_status.get().copied().flatten();
                    let attempt_elapsed_ms = attempt_started
                        .elapsed()
                        .as_millis()
                        .min(u128::from(u64::MAX))
                        as u64;
                    let attempt_complete = result.is_ok() && terminal_status.is_none();
                    let budget_exhausted = terminal_status
                        == Some(crate::core_protocol::TASK_TERMINAL_BUDGET_EXHAUSTED);
                    previous_attempt_budget_exhausted |= budget_exhausted;
                    let Some((run_id, attempt_index)) = attempt else {
                        // Exhausting the first attempt budget is not a task
                        // failure: for eligible ordinary tasks adopt exactly
                        // one bounded automatic continuation with a checkpoint
                        // resume. The exhausted attempt is recorded as the
                        // run's first attempt and its preserved output feeds
                        // the continuation prompt.
                        let mut adopted_task_continuation = false;
                        if let Some(journal) = &journal {
                            if allow_budget_continuation
                                && budget_exhausted
                                && result.is_ok()
                                && !executor_drain_unknown
                                && load_continuation_context(journal, &task_id).await.is_none()
                            {
                                let max_wall_clock_ms = task_timeout.map(|timeout| {
                                    timeout
                                        .as_millis()
                                        .saturating_mul(2)
                                        .min(u128::from(u64::MAX))
                                        as u64
                                });
                                adopted_task_continuation = ensure_task_continuation_run(
                                    journal,
                                    &task_id,
                                    &workspace_root,
                                    max_wall_clock_ms,
                                )
                                .await;
                            }
                        }
                        if let Some(journal) = &journal {
                            if let Some((mut run, policy)) =
                                load_continuation_context(journal, &task_id).await
                            {
                                is_continuation_run = true;
                                let goal_complete = if let Some(gid) =
                                    policy.linked_goal_id.as_deref()
                                {
                                    let database = journal.database().lock().await;
                                    evohime_local_storage::goal::GoalStore::new(
                                        database.connection(),
                                    )
                                    .get(gid)
                                    .ok()
                                    .flatten()
                                    .is_some_and(|goal| {
                                        matches!(
                                            goal.status,
                                            evohime_local_storage::goal::GoalStatus::Completed
                                        ) && goal.remaining_criteria.is_empty()
                                    })
                                } else {
                                    false
                                };
                                if result.is_err() {
                                    let database = journal.database().lock().await;
                                    let _ = evohime_local_storage::domains::runs::transition_run(
                                        database.connection(),
                                        &run.run_id,
                                        "running",
                                        if executor_drain_unknown {
                                            "blocked"
                                        } else {
                                            "failed"
                                        },
                                        Some(if executor_drain_unknown {
                                            "task_timeout_drain_unknown"
                                        } else {
                                            "agent_run_failed"
                                        }),
                                        crate::task_memory::now_millis() as i64,
                                    );
                                    break;
                                }
                                if goal_complete && attempt_complete {
                                    let database = journal.database().lock().await;
                                    let _ = evohime_local_storage::domains::runs::transition_run(
                                        database.connection(),
                                        &run.run_id,
                                        "running",
                                        "completed",
                                        Some("goal_completed"),
                                        crate::task_memory::now_millis() as i64,
                                    );
                                    break;
                                }
                                // A continuation report is checkpoint data, not a chat
                                // answer. Only the dispatcher emits the single terminal result.
                                if let Ok(output) = &result {
                                    if !output.trim().is_empty() {
                                        last_attempt_output = Some(output.clone());
                                    }
                                }
                                if run.continuation_index == 0 {
                                    let fingerprint = format!("{task_id}:1");
                                    let now = crate::task_memory::now_millis() as i64;
                                    let mut database = journal.database().lock().await;
                                    if matches!(
                                        evohime_local_storage::domains::runs::reserve_attempt(
                                            database.connection_mut(),
                                            &run.run_id,
                                            "task",
                                            &fingerprint,
                                            0,
                                            0,
                                            now,
                                        ),
                                        Ok(true)
                                    ) {
                                        let result_json = serde_json::to_vec(&serde_json::json!({
                                            "success": attempt_complete,
                                            "terminal_status": terminal_status,
                                            "elapsed_ms": attempt_elapsed_ms,
                                            "report_preview": attempt_report_preview(&result),
                                            "error": serde_json::Value::Null,
                                        }))
                                        .unwrap_or_default();
                                        let _ =
                                            evohime_local_storage::domains::runs::finish_attempt(
                                                database.connection(),
                                                &run.run_id,
                                                1,
                                                if attempt_complete {
                                                    "completed"
                                                } else {
                                                    "failed"
                                                },
                                                &result_json,
                                                now,
                                            );
                                        run.continuation_index = 1;
                                    }
                                }
                                // An adopted task continuation resumes exactly
                                // once from this exhausted attempt instead of
                                // closing here; goal and external runs keep
                                // their existing budget-limited termination.
                                if budget_exhausted && !adopted_task_continuation {
                                    let database = journal.database().lock().await;
                                    if let Some(gid) = policy.linked_goal_id.as_deref() {
                                        if let Ok(Some(goal_now)) =
                                            evohime_local_storage::goal::GoalStore::new(
                                                database.connection(),
                                            )
                                            .get(gid)
                                        {
                                            if goal_now.status
                                                == evohime_local_storage::goal::GoalStatus::Active
                                            {
                                                let cmd_hash = crate::sha256_hex(
                                                    format!(
                                                        "budget:{gid}:{}:{}",
                                                        goal_now.version, run.continuation_index
                                                    )
                                                    .as_bytes(),
                                                );
                                                let _ = evohime_local_storage::goal::GoalStore::new(
                                                    database.connection(),
                                                )
                                                .transition(
                                                    gid,
                                                    goal_now.version,
                                                    evohime_local_storage::goal::GoalStatus::BudgetLimited,
                                                    crate::goal::GoalCommand::new(
                                                        "core",
                                                        &format!(
                                                            "goal-budget:{task_id}:{}", run.continuation_index
                                                        ),
                                                        &cmd_hash,
                                                    ),
                                                );
                                            }
                                        }
                                    }

                                    let _ = evohime_local_storage::domains::runs::transition_run(
                                        database.connection(),
                                        &run.run_id,
                                        "running",
                                        "budget_limited",
                                        Some("continuation_budget_limited"),
                                        crate::task_memory::now_millis() as i64,
                                    );
                                    break;
                                }
                                continuation_index = run.continuation_index.max(1);
                                continuation_context = Some((run, policy));
                                continue;
                            }
                        }
                        break;
                    };
                    continuation_index = continuation_index.saturating_add(1);
                    let success = attempt_complete;
                    let mut required_gates_passed = terminal_status.is_none();
                    let mut pending_approval = false;
                    let mut pending_approval_id: Option<String> = None;
                    let mut gate_unknown = false;
                    let mut gate_non_retryable = false;
                    if success {
                        if let Some((_, policy)) = &continuation_context {
                            for gate in &policy.gates {
                                let outcome = match executor.as_ref() {
                                    Some(executor) => {
                                        executor
                                            .execute_continuation_gate(
                                                gate.clone(),
                                                task_id.clone(),
                                                workspace_root.clone(),
                                                cancellation.clone(),
                                            )
                                            .await
                                    }
                                    None => crate::continuation::GateOutcome::Unavailable {
                                        code: "gate_executor_unavailable".into(),
                                    },
                                };
                                if let Some((run, _)) = &continuation_context {
                                    let (status, evidence_ref, error_code) = match &outcome {
                                        crate::continuation::GateOutcome::Passed {
                                            evidence_ref,
                                        } => ("passed", Some(evidence_ref.clone()), None),
                                        crate::continuation::GateOutcome::PendingApproval {
                                            ..
                                        } => (
                                            "pending_approval",
                                            None,
                                            Some("approval_required".into()),
                                        ),
                                        crate::continuation::GateOutcome::Failed {
                                            code, ..
                                        } => ("failed", None, Some(code.clone())),
                                        crate::continuation::GateOutcome::Unavailable { code } => {
                                            ("unavailable", None, Some(code.clone()))
                                        }
                                    };
                                    let Some(journal) = journal.as_ref() else {
                                        gate_unknown = true;
                                        break;
                                    };
                                    let database = journal.database().lock().await;
                                    let _ = evohime_local_storage::domains::runs::record_gate_result(
                                            database.connection(),
                                            &evohime_local_storage::domains::runs::GateResultRecord {
                                                run_id: run.run_id.clone(),
                                                gate_id: gate.id.clone(),
                                                attempt_index,
                                                status: status.into(),
                                                evidence_ref,
                                                error_code,
                                                created_at_ms: crate::task_memory::now_millis() as i64,
                                            },
                                        );
                                }
                                match outcome {
                                    crate::continuation::GateOutcome::Passed { .. } => {}
                                    crate::continuation::GateOutcome::PendingApproval {
                                        approval_id,
                                    } => {
                                        required_gates_passed = false;
                                        pending_approval = true;
                                        pending_approval_id = Some(approval_id);
                                        break;
                                    }
                                    crate::continuation::GateOutcome::Failed {
                                        retryable, ..
                                    } => {
                                        required_gates_passed = false;
                                        gate_non_retryable |= !retryable;
                                        gate_unknown |= retryable;
                                        break;
                                    }
                                    crate::continuation::GateOutcome::Unavailable { .. } => {
                                        required_gates_passed = false;
                                        gate_unknown = true;
                                        break;
                                    }
                                }
                            }
                        }
                    } else {
                        required_gates_passed = false;
                    }
                    let decision = if let Some((run, policy)) = &continuation_context {
                        let Some(journal) = journal.as_ref() else {
                            result = Err(AgentRunError::Internal(
                                "continuation journal disappeared".into(),
                            ));
                            break;
                        };
                        let database = journal.database().lock().await;
                        let result_json = serde_json::to_vec(&serde_json::json!({
                            "success": success,
                            "terminal_status": terminal_status,
                            "elapsed_ms": attempt_elapsed_ms,
                            "executor_drain_unknown": executor_drain_unknown,
                            "report_preview": attempt_report_preview(&result),
                            "error": result.as_ref().err().map(ToString::to_string)
                        }))
                        .unwrap_or_default();
                        let _ = evohime_local_storage::domains::runs::finish_attempt(
                            database.connection(),
                            &run_id,
                            attempt_index,
                            if success { "completed" } else { "failed" },
                            &result_json,
                            crate::task_memory::now_millis() as i64,
                        );
                        let mut goal_stagnated = false;
                        if let Some(gid) = policy.linked_goal_id.as_deref() {
                            if let Ok(Some(goal_after)) =
                                evohime_local_storage::goal::GoalStore::new(database.connection())
                                    .get(gid)
                            {
                                let completed_after = goal_after.success_criteria.iter().filter(|c| c.status == evohime_local_storage::goal::GoalCriterionStatus::Verified).count();
                                if result.is_ok()
                                    && goal_after.status
                                        == evohime_local_storage::goal::GoalStatus::Active
                                {
                                    if completed_after > completed_before {
                                        stagnation_count = 0;
                                    } else {
                                        stagnation_count = stagnation_count.saturating_add(1);
                                        if stagnation_count >= 3 {
                                            goal_stagnated = true;
                                            let cmd_hash = crate::sha256_hex(
                                                format!(
                                                    "stagnation:{gid}:{}:{}",
                                                    goal_after.version, continuation_index
                                                )
                                                .as_bytes(),
                                            );
                                            let _ = evohime_local_storage::goal::GoalStore::new(database.connection()).transition(
                                                gid,
                                                goal_after.version,
                                                evohime_local_storage::goal::GoalStatus::Blocked,
                                                crate::goal::GoalCommand::new("core", &format!("goal-stagnation:{task_id}:{continuation_index}"), &cmd_hash),
                                            );
                                        }
                                    }
                                }
                            }
                        }
                        let goal_criteria_complete =
                            policy.linked_goal_id.as_ref().is_none_or(|goal_id| {
                                evohime_local_storage::goal::GoalStore::new(database.connection())
                                    .get(goal_id)
                                    .ok()
                                    .flatten()
                                    .is_some_and(|goal| {
                                        matches!(
                                            goal.status,
                                            evohime_local_storage::goal::GoalStatus::Completed
                                        ) && goal.remaining_criteria.is_empty()
                                    })
                            });
                        let decision = if executor_drain_unknown {
                            crate::continuation::Decision::Blocked
                        } else if budget_exhausted {
                            crate::continuation::Decision::BudgetLimited
                        } else {
                            crate::continuation::decide(&crate::continuation::DecisionEvidence {
                                required_gates_passed,
                                goal_criteria_complete,
                                pending_approval,
                                unknown_outcome: result.is_err() || gate_unknown || goal_stagnated,
                                non_retryable_failure: result.is_err() || gate_non_retryable,
                                continuation_index: continuation_index as u32,
                                max_continuations: run.max_continuations as u32,
                                model_turns: continuation_index as u32,
                                max_model_turns: run.max_model_turns as u32,
                                ..Default::default()
                            })
                        };
                        let next_state = match decision {
                            crate::continuation::Decision::Complete => "completed",
                            crate::continuation::Decision::BudgetLimited => "budget_limited",
                            crate::continuation::Decision::StopFailed => "failed",
                            crate::continuation::Decision::StopUser => "stopped",
                            crate::continuation::Decision::PauseForApproval => "waiting_approval",
                            crate::continuation::Decision::Blocked => "blocked",
                            crate::continuation::Decision::Continue => "running",
                        };
                        if let Some(approval_id) = pending_approval_id {
                            let _ = events
                                .send(CoreEvent::ApprovalRequired {
                                    task_id: task_id.clone(),
                                    approval_id,
                                    tool_name: "continuation_gate".into(),
                                    permission: "continuation_gate".into(),
                                    scope: workspace_root
                                        .to_string_lossy()
                                        .chars()
                                        .take(256)
                                        .collect(),
                                    preview: evohime_permissions::ApprovalPreview {
                                        kind: "continuation_gate".into(),
                                        summary: "Continuation gate requires user approval".into(),
                                        command: None,
                                        cwd: None,
                                        path: None,
                                        details: None,
                                        truncated: false,
                                    },
                                })
                                .await;
                        }
                        if next_state == "budget_limited" {
                            if let Some(gid) = policy.linked_goal_id.as_deref() {
                                if let Ok(Some(goal_now)) =
                                    evohime_local_storage::goal::GoalStore::new(
                                        database.connection(),
                                    )
                                    .get(gid)
                                {
                                    if goal_now.status
                                        == evohime_local_storage::goal::GoalStatus::Active
                                    {
                                        let cmd_hash = crate::sha256_hex(
                                            format!(
                                                "budget:{gid}:{}:{}",
                                                goal_now.version, continuation_index
                                            )
                                            .as_bytes(),
                                        );
                                        let _ = evohime_local_storage::goal::GoalStore::new(
                                            database.connection(),
                                        )
                                        .transition(
                                            gid,
                                            goal_now.version,
                                            evohime_local_storage::goal::GoalStatus::BudgetLimited,
                                            crate::goal::GoalCommand::new(
                                                "core",
                                                &format!(
                                                    "goal-budget:{task_id}:{continuation_index}"
                                                ),
                                                &cmd_hash,
                                            ),
                                        );
                                    }
                                }
                            }
                        }
                        if next_state != "running" {
                            let _ = evohime_local_storage::domains::runs::transition_run(
                                database.connection(),
                                &run.run_id,
                                "running",
                                next_state,
                                Some(&if executor_drain_unknown {
                                    "task_timeout_drain_unknown".to_owned()
                                } else {
                                    format!("continuation_{next_state}")
                                }),
                                crate::task_memory::now_millis() as i64,
                            );
                        }
                        decision
                    } else {
                        crate::continuation::Decision::Complete
                    };
                    // A returned message is not evidence that the outer continuation completed.
                    if result.is_ok() && terminal_status.is_none() {
                        terminal_status = match decision {
                            crate::continuation::Decision::Complete
                            | crate::continuation::Decision::Continue => None,
                            crate::continuation::Decision::BudgetLimited => {
                                Some(crate::core_protocol::TASK_TERMINAL_BUDGET_EXHAUSTED)
                            }
                            _ => Some(crate::core_protocol::TASK_TERMINAL_PARTIAL),
                        };
                    }
                    if matches!(decision, crate::continuation::Decision::Continue) {
                        // Preserve the checkpoint for the next attempt without
                        // publishing another assistant answer in the running chat.
                        if let Ok(output) = &result {
                            if !output.trim().is_empty() {
                                last_attempt_output = Some(output.clone());
                            }
                        }
                        continue;
                    }
                    break;
                }
                // Propagate cancellation to child tokens before finalization on
                // every failure, not just the explicit StopTask command.
                if result.is_err() {
                    cancellation.cancel();
                }
                heartbeat_cancel.cancel();
                if let Some(heartbeat_task) = heartbeat_task {
                    let _ = heartbeat_task.await;
                }
                let heartbeat_error = heartbeat_failure.lock().await.clone();
                if let Some(journal) = &journal {
                    let checkpoint_status = if heartbeat_error.is_some() || executor_drain_unknown {
                        crate::task_checkpoint::CheckpointStatus::Conflicted
                    } else if result.is_ok() && terminal_status.is_none() {
                        crate::task_checkpoint::CheckpointStatus::Completed
                    } else if result.is_ok() || matches!(&result, Err(AgentRunError::Cancelled)) {
                        crate::task_checkpoint::CheckpointStatus::Paused
                    } else {
                        crate::task_checkpoint::CheckpointStatus::Failed
                    };
                    let reason = match checkpoint_status {
                        crate::task_checkpoint::CheckpointStatus::Completed => {
                            crate::task_checkpoint::CheckpointCaptureReason::Completed
                        }
                        crate::task_checkpoint::CheckpointStatus::Paused => {
                            crate::task_checkpoint::CheckpointCaptureReason::Paused
                        }
                        _ => crate::task_checkpoint::CheckpointCaptureReason::Failed,
                    };
                    let checkpoint_runtime =
                        crate::task_checkpoint::TaskCheckpointRuntime::new(journal.clone());
                    if let Err(error) = checkpoint_runtime
                        .capture(&task_id, &workspace_root, checkpoint_status, reason, None)
                        .await
                    {
                        if result.is_ok() {
                            result = Err(AgentRunError::Internal(format!(
                                "task checkpoint could not be persisted: {error}"
                            )));
                        }
                    }
                    // A timed-out executor that did not acknowledge the
                    // bounded drain may still have an unknown effect. Keep
                    // the existing durable run unresolved for reconciliation.
                    if executor_drain_unknown {
                        let _ = journal
                            .record_audit(
                                &task_id,
                                "task.executor_drain_unknown",
                                br#"{"reason_code":"task_timeout_drain_unknown"}"#,
                            )
                            .await;
                    } else if heartbeat_error.is_none() || result.is_err() {
                        let _ = journal
                            .complete_agent_run(
                                &run_id,
                                result.is_ok() && terminal_status.is_none(),
                            )
                            .await;
                    }
                }
                let (events, kernel_host) = {
                    let state_guard = state.lock().await;
                    (state_guard.events.clone(), state_guard.kernel_host.clone())
                };
                if let Some(kernel_host) = kernel_host {
                    kernel_host.stop_sessions_for_task(&task_id).await;
                }
                let _ = hive_worktree_lease;
                if let Some(lease) = chat_worktree_lease.as_ref() {
                    // An active detached workflow can still use the root.
                    // Unknown executor/workflow state preserves its worktree.
                    let safe_to_finalize = !executor_drain_unknown
                        && match journal.as_ref() {
                            Some(journal) => {
                                matches!(journal.has_active_workflow_run(&task_id).await, Ok(false))
                            }
                            None => true,
                        };
                    if safe_to_finalize {
                        let _ =
                            crate::chat_worktree::finalize_chat_worktree(journal.as_ref(), lease)
                                .await;
                    } else {
                        write_model_trace(
                            "task.chat_worktree_preserved",
                            serde_json::json!({
                                "task_id": task_id,
                                "reason": if executor_drain_unknown {
                                    "executor_drain_unknown"
                                } else {
                                    "workflow_active_or_unknown"
                                },
                            }),
                        );
                    }
                }
                // Do not announce availability or admit the same task ID
                // while its earlier executor or cleanup is still draining.
                state.lock().await.tasks.remove(&task_id);
                if let Err(error) = &result {
                    let _ = events
                        .send(CoreEvent::RoutingTrace {
                            task_id: task_id.clone(),
                            trace: routing_failure_trace(&run_id, error),
                        })
                        .await;
                }
                match (result, heartbeat_error) {
                    (Ok(_), Some(error)) => {
                        emit_task_failed(
                            &events,
                            task_id,
                            format!(
                                "agent run lease was lost; outcome requires reconciliation: {error}"
                            ),
                            queen_task,
                        )
                        .await;
                    }
                    (Ok(final_message), None) => {
                        if is_continuation_run {
                            let _ = events
                                .send(CoreEvent::TaskCompleted {
                                    task_id,
                                    final_message,
                                    terminal_status,
                                })
                                .await;
                        } else if allow_budget_continuation
                            && terminal_status
                                == Some(crate::core_protocol::TASK_TERMINAL_BUDGET_EXHAUSTED)
                        {
                            // The executor handed the typed budget status over
                            // for a possible continuation, but this dispatch
                            // adopted none (storage unavailable or adoption
                            // failed). Close the task here so `budget_exhausted`
                            // is never silent and never emitted twice.
                            let _ = events
                                .send(CoreEvent::TaskCompleted {
                                    task_id,
                                    final_message,
                                    terminal_status,
                                })
                                .await;
                        }
                    }
                    (Err(error), _) => {
                        let task_id = task_id;
                        if matches!(error, AgentRunError::Cancelled) {
                            let _ = events.send(CoreEvent::TaskStopped { task_id }).await;
                        } else if executor_drain_unknown {
                            emit_task_failed(
                                &events,
                                task_id,
                                format!("{error}; task_timeout_drain_unknown: итог исполнения не подтверждён, требуется сверка состояния"),
                                queen_task,
                            )
                            .await;
                        } else {
                            emit_task_failed(
                                &events,
                                task_id,
                                crate::conversation_event_log::terminal_agent_failure_summary(
                                    &error,
                                ),
                                queen_task,
                            )
                            .await;
                        }
                    }
                }
            });
        }
        CoreCommand::ResolveRoutingDecision {
            trace_id,
            approve,
            reply,
        } => {
            let approvals = state.lock().await.routing_approvals.clone();
            match approvals.resolve(&trace_id, approve).await {
                Ok(_) => {
                    state
                        .lock()
                        .await
                        .routing_decisions
                        .insert(trace_id, approve);
                    let _ = reply.send(Ok(serde_json::json!({"accepted": true})
                        .to_string()
                        .into_bytes()));
                }
                Err(error) => {
                    let _ = reply.send(Err(error));
                }
            }
        }
        CoreCommand::ExtractAmbientMemory { episode_id } => {
            let (executor, events) = {
                let state = state.lock().await;
                (state.executor.clone(), state.events.clone())
            };
            let Some(executor) = executor else {
                return;
            };
            // Извлечение не держит очередь команд: эпизод уже закрыт, и
            // ждать его разбора некому.
            let Some(background_permit) = state.lock().await.background_tasks.try_acquire() else {
                return;
            };
            tokio::spawn(async move {
                let _background_permit = background_permit;
                executor.extract_ambient_memory(episode_id, events).await;
            });
        }
        CoreCommand::StopTask { task_id } => {
            let state_guard = state.lock().await;
            if let Some(active) = state_guard.tasks.get(&task_id) {
                // A stop request is not successful draining. The executor
                // owns the active entry until finalization.
                active.cancellation.cancel();
            }
        }
        _ => unreachable!("command routed to the wrong coordinator domain"),
    }
}

const TASK_CANCEL_DRAIN_GRACE: Duration = Duration::from_secs(2);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TimeoutDrain {
    Drained,
    Unknown,
}

async fn await_with_optional_timeout<F>(
    timeout_duration: Option<Duration>,
    future: F,
    cancellation: &CancellationToken,
    drain_grace: Duration,
) -> Result<F::Output, TimeoutDrain>
where
    F: std::future::Future,
{
    match timeout_duration {
        Some(duration) => {
            // Retain the executor after its deadline; cancellation gets one
            // bounded opportunity to drain. A non-cooperative executor must
            // not hang Core, nor be mistaken for a confirmed completion.
            tokio::pin!(future);
            match timeout(duration, &mut future).await {
                Ok(result) => Ok(result),
                Err(_) => {
                    cancellation.cancel();
                    let drain = if timeout(drain_grace, &mut future).await.is_ok() {
                        TimeoutDrain::Drained
                    } else {
                        TimeoutDrain::Unknown
                    };
                    Err(drain)
                }
            }
        }
        None => Ok(future.await),
    }
}

fn task_timeout_duration(timeout_secs: u64) -> Option<Duration> {
    (timeout_secs > 0).then(|| Duration::from_secs(timeout_secs))
}

async fn load_continuation_context(
    journal: &crate::EventJournal,
    task_id: &str,
) -> Option<(
    evohime_local_storage::domains::runs::RunRecord,
    crate::continuation::ContinuationPolicyV1,
)> {
    let database = journal.database().lock().await;
    let run = evohime_local_storage::domains::runs::get_run_by_task(database.connection(), task_id)
        .ok()
        .flatten()?;
    let policy = serde_json::from_slice::<crate::continuation::ContinuationPolicyV1>(
        &evohime_local_storage::domains::runs::get_policy(
            database.connection(),
            &run.policy_id,
            run.policy_revision,
            &run.owner_scope,
        )
        .ok()
        .flatten()?
        .canonical_json,
    )
    .ok()?;
    Some((run, policy))
}

pub(crate) async fn ensure_goal_continuation_run(
    journal: &crate::EventJournal,
    task_id: &str,
    workspace_root: &std::path::Path,
    goal_id: &str,
) {
    let database = journal.database().lock().await;
    if evohime_local_storage::domains::runs::get_run_by_task(database.connection(), task_id)
        .ok()
        .flatten()
        .is_some()
    {
        return;
    }
    let store = evohime_local_storage::goal::GoalStore::new(database.connection());
    let Ok(Some(mut goal)) = store.get(goal_id) else {
        return;
    };
    if matches!(
        goal.status,
        evohime_local_storage::goal::GoalStatus::Completed
            | evohime_local_storage::goal::GoalStatus::Cancelled
    ) {
        return;
    }
    if matches!(
        goal.status,
        evohime_local_storage::goal::GoalStatus::Paused
            | evohime_local_storage::goal::GoalStatus::Blocked
            | evohime_local_storage::goal::GoalStatus::BudgetLimited
    ) {
        let cmd_hash = crate::sha256_hex(format!("resume:{goal_id}:{task_id}").as_bytes());
        if let Ok(resumed) = store.transition(
            goal_id,
            goal.version,
            evohime_local_storage::goal::GoalStatus::Active,
            crate::goal::GoalCommand::new(
                "core",
                &format!("goal-resume:{task_id}:{goal_id}"),
                &cmd_hash,
            ),
        ) {
            goal = resumed.goal;
        }
    }
    let now = crate::task_memory::now_millis() as i64;
    let max_continuations = goal.continuation_budget.unwrap_or(12).clamp(1, 50) as u32;
    let policy_id = format!("goal-policy:{goal_id}");
    let workspace_path = workspace_root.to_string_lossy();
    let owner_scope = crate::task_memory::project_scope_id(&workspace_path);
    let mut policy = crate::continuation::ContinuationPolicyV1 {
        schema_version: crate::continuation::POLICY_SCHEMA_VERSION,
        id: policy_id.clone(),
        revision: 1,
        scope: crate::continuation::ScopeRef {
            kind: crate::continuation::ScopeKind::Goal,
            owner_scope: owner_scope.clone(),
            workspace_id: owner_scope.clone(),
        },
        actor: "core".into(),
        enabled: true,
        linked_goal_id: Some(goal_id.to_owned()),
        budget: crate::continuation::BudgetV1 {
            max_continuations,
            max_model_turns: max_continuations.saturating_mul(4),
            max_tokens: goal.token_budget,
            max_cost_micros: goal.cost_budget_micros,
            max_wall_clock_ms: None,
        },
        require_workspace_change_before_retry: false,
        stop_on_user_interaction: true,
        stop_on_approval_required: true,
        stop_on_unknown_outcome: false,
        gates: Vec::new(),
        completion_mode: crate::continuation::CompletionMode::GoalCriteriaAndGates,
        created_at_ms: now,
        updated_at_ms: now,
        content_hash: String::new(),
    };
    if let Ok(hash) = policy.compute_hash() {
        policy.content_hash = hash;
    }
    let Ok(canonical_json) = serde_json::to_vec(&policy) else {
        return;
    };
    let _ = evohime_local_storage::domains::runs::save_policy(
        database.connection(),
        &evohime_local_storage::domains::runs::PolicyRecord {
            policy_id: policy_id.clone(),
            revision: 1,
            owner_scope: owner_scope.clone(),
            actor: "core".into(),
            enabled: true,
            canonical_json,
            content_hash: policy.content_hash.clone(),
            created_at_ms: now,
            updated_at_ms: now,
        },
    );
    let _ = evohime_local_storage::domains::runs::create_run(
        database.connection(),
        &evohime_local_storage::domains::runs::RunRecord {
            run_id: format!("goal-run:{task_id}"),
            idempotency_key: format!("goal-run:{task_id}:{goal_id}"),
            task_id: task_id.to_owned(),
            owner_scope,
            policy_id,
            policy_revision: 1,
            policy_hash: policy.content_hash,
            goal_id: Some(goal_id.to_owned()),
            goal_version: Some(goal.version as i64),
            state: "running".into(),
            continuation_index: 0,
            max_continuations: max_continuations as i64,
            max_model_turns: max_continuations.saturating_mul(4) as i64,
            used_model_turns: 0,
            token_budget: goal.token_budget.map(|v| v as i64),
            token_used: 0,
            cost_budget_micros: goal.cost_budget_micros.map(|v| v as i64),
            cost_used_micros: 0,
            stop_reason: None,
            prompt: None,
            workspace_path: Some(workspace_root.to_string_lossy().into_owned()),
            created_at_ms: now,
            updated_at_ms: now,
        },
    );
}

/// Pure rule deciding which dispatches may hand a typed `budget_exhausted`
/// over to one bounded automatic continuation. Queen and Hive keep their own
/// lifecycles, goal tasks follow the goal policy, standalone chats close with
/// the answer, and only journalled dispatches have the durable state needed
/// to adopt a continuation.
fn budget_continuation_eligible(
    has_journal: bool,
    queen_task: bool,
    hive_route: bool,
    goal_linked: bool,
    standalone_chat: bool,
) -> bool {
    has_journal && !queen_task && !hive_route && !goal_linked && !standalone_chat
}

/// Creates the bounded continuation run/policy for an ordinary task whose
/// attempt reported `budget_exhausted`. Mirrors [`ensure_goal_continuation_run`]
/// without goal linkage: at most one automatic resume, no gates, and no
/// model-controlled authority. Returns true when a usable run exists after the
/// call so the coordinating loop can adopt it immediately.
///
/// # Errors
///
/// Never fails loudly: storage unavailability degrades to `false`, and the
/// caller keeps the existing terminal emission path.
pub(crate) async fn ensure_task_continuation_run(
    journal: &crate::EventJournal,
    task_id: &str,
    workspace_root: &std::path::Path,
    max_wall_clock_ms: Option<u64>,
) -> bool {
    // One exhausted attempt plus exactly one resume: `decide()` treats
    // `continuation_index >= max_continuations` as BudgetLimited, while a
    // successful attempt completes earlier through the gates/criteria
    // defaults of a goal-free policy.
    const TASK_MAX_CONTINUATIONS: u32 = 2;
    let database = journal.database().lock().await;
    if evohime_local_storage::domains::runs::get_run_by_task(database.connection(), task_id)
        .ok()
        .flatten()
        .is_some()
    {
        return true;
    }
    let now = crate::task_memory::now_millis() as i64;
    let policy_id = format!("task-policy:{task_id}");
    let workspace_path = workspace_root.to_string_lossy();
    let owner_scope = crate::task_memory::project_scope_id(&workspace_path);
    let mut policy = crate::continuation::ContinuationPolicyV1 {
        schema_version: crate::continuation::POLICY_SCHEMA_VERSION,
        id: policy_id.clone(),
        revision: 1,
        scope: crate::continuation::ScopeRef {
            kind: crate::continuation::ScopeKind::Run,
            owner_scope: owner_scope.clone(),
            workspace_id: owner_scope.clone(),
        },
        actor: "core".into(),
        enabled: true,
        linked_goal_id: None,
        budget: crate::continuation::BudgetV1 {
            max_continuations: TASK_MAX_CONTINUATIONS,
            max_model_turns: TASK_MAX_CONTINUATIONS.saturating_mul(2),
            max_tokens: None,
            max_cost_micros: None,
            max_wall_clock_ms,
        },
        // Research-only resumes are legitimate: the first attempt may have
        // gathered evidence without touching files yet. Loop protection comes
        // from the hard attempt cap and the executor's own idle/evidence
        // guards inside every attempt.
        require_workspace_change_before_retry: false,
        stop_on_user_interaction: true,
        stop_on_approval_required: true,
        stop_on_unknown_outcome: false,
        gates: Vec::new(),
        completion_mode: crate::continuation::CompletionMode::GatesOnly,
        created_at_ms: now,
        updated_at_ms: now,
        content_hash: String::new(),
    };
    if let Ok(hash) = policy.compute_hash() {
        policy.content_hash = hash;
    }
    let Ok(canonical_json) = serde_json::to_vec(&policy) else {
        return false;
    };
    let policy_saved = evohime_local_storage::domains::runs::save_policy(
        database.connection(),
        &evohime_local_storage::domains::runs::PolicyRecord {
            policy_id: policy_id.clone(),
            revision: 1,
            owner_scope: owner_scope.clone(),
            actor: "core".into(),
            enabled: true,
            canonical_json,
            content_hash: policy.content_hash.clone(),
            created_at_ms: now,
            updated_at_ms: now,
        },
    )
    .is_ok();
    if !policy_saved {
        return false;
    }
    evohime_local_storage::domains::runs::create_run(
        database.connection(),
        &evohime_local_storage::domains::runs::RunRecord {
            run_id: format!("task-run:{task_id}"),
            idempotency_key: format!("task-run:{task_id}"),
            task_id: task_id.to_owned(),
            owner_scope,
            policy_id,
            policy_revision: 1,
            policy_hash: policy.content_hash,
            goal_id: None,
            goal_version: None,
            state: "running".into(),
            continuation_index: 0,
            max_continuations: TASK_MAX_CONTINUATIONS as i64,
            max_model_turns: TASK_MAX_CONTINUATIONS.saturating_mul(2) as i64,
            used_model_turns: 0,
            token_budget: None,
            token_used: 0,
            cost_budget_micros: None,
            cost_used_micros: 0,
            stop_reason: None,
            prompt: None,
            workspace_path: Some(workspace_root.to_string_lossy().into_owned()),
            created_at_ms: now,
            updated_at_ms: now,
        },
    )
    .is_ok()
}

/// Keep a bounded, user-facing attempt report in the existing diagnostic
/// record, never in the conversation stream. This is the returned answer,
/// not model reasoning or tool output; the next attempt still uses the
/// in-memory checkpoint.
fn attempt_report_preview(result: &Result<String, AgentRunError>) -> Option<String> {
    result
        .as_ref()
        .ok()
        .map(|report| report.trim().chars().take(1_200).collect())
}

fn format_goal_iteration_prompt(
    base_prompt: &str,
    goal: &evohime_local_storage::goal::GoalV1,
    iteration: i64,
    max_iterations: i64,
) -> String {
    let mut criteria_lines = Vec::new();
    for criterion in &goal.success_criteria {
        let status = match criterion.status {
            evohime_local_storage::goal::GoalCriterionStatus::Verified => "verified",
            evohime_local_storage::goal::GoalCriterionStatus::Failed => "failed",
            evohime_local_storage::goal::GoalCriterionStatus::Blocked => "blocked",
            evohime_local_storage::goal::GoalCriterionStatus::Pending => "pending",
        };
        criteria_lines.push(format!(
            "- [{}] {} ({})",
            status, criterion.id, criterion.statement
        ));
    }
    format!(
        "<active_goal id=\"{}\" iteration=\"{}/{}\">\nЦель: {}\nКритерии выполнения:\n{}\nИнструкция: работай над целью до полного выполнения всех критериев. Проверяй результат реальными инструментами и вызывай инструмент `goal_verify` только со ссылкой evidence_ref из Core-confirmed результата этого же task и evidence_summary о том, как именно этот вывод доказывает критерий. В финальном ответе выполни исходную просьбу в её формате; не ограничивайся сообщением о проверке, а при готовом файле укажи его путь и краткое содержание результата.\n</active_goal>\n\n{}",
        goal.id,
        iteration.max(1),
        max_iterations.max(1),
        goal.objective,
        criteria_lines.join("\n"),
        base_prompt
    )
}

fn format_goal_continuation_prompt(
    base_prompt: &str,
    goal: &evohime_local_storage::goal::GoalV1,
    iteration: i64,
    max_iterations: i64,
    previous_attempt_output: Option<&str>,
) -> String {
    let mut prompt = format_goal_iteration_prompt(base_prompt, goal, iteration, max_iterations);
    if iteration > 1 {
        if let Some(previous) = previous_attempt_output
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            let excerpt: String = previous.chars().take(1_200).collect();
            prompt.push_str("\n\n<previous_attempt_summary>\n");
            prompt.push_str(&excerpt);
            prompt.push_str("\n</previous_attempt_summary>\nПродолжай с того места, на котором остановился: не повторяй уже сделанную работу без необходимости, заверши оставшиеся критерии цели и подтверди каждый через `goal_verify`.");
        }
    }
    prompt
}

/// Builds the checkpoint resume prompt for a bounded task-level continuation.
/// One attempt exhausting its iteration budget is not task failure: Core hands
/// the model the preserved result of the previous attempt so research and
/// edits survive the handoff instead of being rediscovered from zero.
fn format_task_continuation_prompt(
    base_prompt: &str,
    continuation_index: i64,
    max_continuations: i64,
    previous_attempt_output: Option<&str>,
) -> String {
    let mut prompt = format!(
        "{base_prompt}\n\n<task_checkpoint attempt=\"{continuation_index}/{max_continuations}\">\nCore: попытка #{continuation_index} из {max_continuations} исчерпала бюджет итераций. Это не провал задачи: её результаты сохранены. Продолжи с контрольной точки: используй уже собранные факты и внесённые изменения, сверься с текущим состоянием файлов перед новыми правками и не повторяй проделанную работу заново. Заверши исходную задачу достигнутым результатом или честно сообщи конкретный блокер.\n</task_checkpoint>"
    );
    if let Some(previous) = previous_attempt_output
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        let excerpt: String = previous.chars().take(1_200).collect();
        prompt.push_str("\n\n<previous_attempt_summary>\n");
        prompt.push_str(&excerpt);
        prompt.push_str("\n</previous_attempt_summary>");
    }
    prompt
}

#[cfg(test)]
mod timeout_tests {
    use super::*;

    #[test]
    fn manual_hive_project_never_substitutes_an_explicit_target() {
        use evohime_hive_contract::settings::{HiveProject, HiveSettings};
        let project = |id: &str| HiveProject {
            project_id: id.into(),
            path: format!("C:/repos/{id}"),
            name: id.into(),
            permissions: Default::default(),
            max_parallel_subagents: None,
        };
        let mut settings = HiveSettings {
            projects: vec![project("first"), project("second")],
            proactive_evolution_enabled: false,
            ..Default::default()
        };
        let selected = resolve_hive_project(&settings, Some("second"), None, None, true)
            .expect("manual project exists even with autonomy disabled");
        assert_eq!(selected.project_id, "second");
        assert!(resolve_hive_project(&settings, Some("missing"), None, None, true).is_none());
        assert!(resolve_hive_project(&settings, Some("missing"), None, None, false).is_none());
        let wrong_root = std::path::Path::new("C:/unregistered");
        assert!(
            resolve_hive_project(&settings, Some("second"), None, Some(wrong_root), true).is_none()
        );
        assert!(resolve_hive_project(&settings, None, None, None, true).is_none());
        settings.set_project_paused("second", true).unwrap();
        let paused = resolve_hive_project(&settings, Some("second"), None, None, true)
            .expect("the caller still checks the exact paused project");
        assert!(settings.is_project_paused(&paused.project_id));
        settings.projects.pop();
        assert!(resolve_hive_project(&settings, Some("second"), None, None, true).is_none());
        assert_eq!(
            resolve_hive_project(&settings, None, None, None, true)
                .unwrap()
                .project_id,
            "first"
        );
    }

    #[tokio::test]
    async fn selected_route_removed_before_start_releases_witness_without_executor_call() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        struct RemovedRoute(Arc<AtomicUsize>);
        impl crate::TaskExecutor for RemovedRoute {
            fn execute(
                &self,
                _task_id: String,
                _prompt: String,
                _cancellation: CancellationToken,
                _events: EventSink,
            ) -> futures_util::future::BoxFuture<'static, Result<String, AgentRunError>>
            {
                self.0.fetch_add(1, Ordering::SeqCst);
                Box::pin(async { Err(AgentRunError::Internal("unexpected invocation".into())) })
            }
            fn resolve_session_route(
                &self,
                _provider: Option<&str>,
                _profile_id: Option<&str>,
            ) -> Result<Option<String>, String> {
                Err("route_removed".into())
            }
        }
        let dir = tempfile::tempdir().unwrap();
        let calls = Arc::new(AtomicUsize::new(0));
        let (coordinator, mut events) =
            TaskCoordinator::new_with_executor(16, Some(Arc::new(RemovedRoute(calls.clone()))));
        let suffix = uuid::Uuid::new_v4();
        let task = format!("local-assistant-task-selected-{suffix}");
        let chat = format!("local-assistant-chat-{suffix}");
        let gateway = Arc::new(evohime_model_gateway::mock_gateway(vec![]));
        let weak = Arc::downgrade(&gateway);
        let deny: crate::local_assistant_followup::Liveness =
            Arc::new(|| Box::pin(async { false }));
        assert!(crate::local_assistant_followup::bind_gateway(
            &task,
            gateway,
            deny.clone()
        ));
        coordinator
            .dispatch(CoreCommand::StartTask {
                task_id: task.clone(),
                prompt: "read only".into(),
                workspace_root: Some(dir.path().to_path_buf()),
                hive_project_root: None,
                hive_project_id: None,
                preferred_route_hint: Some("cloud".into()),
                conversation: Some(crate::ConversationTaskContext {
                    conversation_id: chat,
                    before_sequence: 0,
                }),
                goal_id: None,
                session_binding: Some(crate::SessionBinding {
                    provider: Some("openai_compatible".into()),
                    profile_id: Some("rout".into()),
                    model: Some("qwen/qwen4-35b".into()),
                    permission_mode: Some(evohime_permissions::PermissionMode::Deny),
                    ..Default::default()
                }),
            })
            .await
            .unwrap();
        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                if let CoreEvent::TaskFailed { task_id, error } = events.recv().await.unwrap() {
                    if task_id == task {
                        assert_eq!(error, "route_removed");
                        break;
                    }
                }
            }
            while crate::local_assistant_followup::gateway_guard(&task).is_some() {
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
        assert_eq!(calls.load(Ordering::SeqCst), 0);
        assert!(weak.upgrade().is_none());
        assert!(crate::local_assistant_followup::bind_gateway(
            &task,
            Arc::new(evohime_model_gateway::mock_gateway(vec![])),
            deny,
        ));
        crate::local_assistant_followup::forget_gateway(&task);
    }

    #[tokio::test]
    async fn zero_task_timeout_waits_for_execution_to_finish() {
        let cancellation = CancellationToken::new();
        let result = await_with_optional_timeout(
            task_timeout_duration(0),
            async {
                tokio::time::sleep(Duration::from_millis(5)).await;
                7
            },
            &cancellation,
            Duration::from_millis(10),
        )
        .await;

        assert_eq!(result, Ok(7));
    }

    #[tokio::test]
    async fn positive_task_timeout_still_applies() {
        assert_eq!(task_timeout_duration(1), Some(Duration::from_secs(1)));
        let cancellation = CancellationToken::new();
        let result = await_with_optional_timeout(
            Some(Duration::from_millis(1)),
            std::future::pending::<()>(),
            &cancellation,
            Duration::from_millis(1),
        )
        .await;

        assert_eq!(result, Err(TimeoutDrain::Unknown));
        assert!(cancellation.is_cancelled());
    }

    #[tokio::test]
    async fn deadline_signals_executor_and_waits_for_bounded_cooperative_drain() {
        let cancellation = CancellationToken::new();
        let observer = cancellation.clone();
        let drained = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let flag = Arc::clone(&drained);
        let result = await_with_optional_timeout(
            Some(Duration::from_millis(1)),
            async move {
                observer.cancelled().await;
                flag.store(true, std::sync::atomic::Ordering::SeqCst);
            },
            &cancellation,
            Duration::from_secs(1),
        )
        .await;
        assert_eq!(result, Err(TimeoutDrain::Drained));
        assert!(drained.load(std::sync::atomic::Ordering::SeqCst));
    }

    #[tokio::test]
    async fn stopping_task_keeps_identity_until_executor_cleanup_finishes() {
        struct DrainExecutor {
            starts: Arc<std::sync::atomic::AtomicUsize>,
            started: Arc<tokio::sync::Notify>,
            stopping: Arc<tokio::sync::Notify>,
            release: Arc<tokio::sync::Semaphore>,
        }

        impl crate::TaskExecutor for DrainExecutor {
            fn execute(
                &self,
                _task_id: String,
                _prompt: String,
                cancellation: CancellationToken,
                _events: EventSink,
            ) -> futures_util::future::BoxFuture<'static, Result<String, AgentRunError>>
            {
                let starts = self.starts.clone();
                let started = self.started.clone();
                let stopping = self.stopping.clone();
                let release = self.release.clone();
                Box::pin(async move {
                    starts.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                    started.notify_one();
                    cancellation.cancelled().await;
                    stopping.notify_one();
                    let _permit = release.acquire().await.expect("cleanup barrier");
                    Err(AgentRunError::Cancelled)
                })
            }
        }

        let executor = Arc::new(DrainExecutor {
            starts: Arc::new(std::sync::atomic::AtomicUsize::new(0)),
            started: Arc::new(tokio::sync::Notify::new()),
            stopping: Arc::new(tokio::sync::Notify::new()),
            release: Arc::new(tokio::sync::Semaphore::new(0)),
        });
        let (coordinator, mut events) =
            TaskCoordinator::new_with_executor(16, Some(executor.clone()));
        let root = tempfile::tempdir().expect("workspace");
        let start = || CoreCommand::StartTask {
            task_id: "draining-task".into(),
            prompt: "test".into(),
            workspace_root: Some(root.path().to_path_buf()),
            hive_project_root: None,
            hive_project_id: None,
            preferred_route_hint: None,
            conversation: None,
            goal_id: None,
            session_binding: None,
        };
        coordinator.dispatch(start()).await.expect("start");
        timeout(Duration::from_secs(5), executor.started.notified())
            .await
            .expect("started");
        coordinator
            .dispatch(CoreCommand::StopTask {
                task_id: "draining-task".into(),
            })
            .await
            .expect("stop");
        timeout(Duration::from_secs(5), executor.stopping.notified())
            .await
            .expect("stopping");
        assert!(coordinator.has_active_task("draining-task").await);

        coordinator.dispatch(start()).await.expect("duplicate");
        // A subsequent reply-bearing command is a deterministic FIFO barrier
        // proving the duplicate has been processed before cleanup can finish.
        let (reply, response) = tokio::sync::oneshot::channel();
        coordinator
            .dispatch(CoreCommand::ResolveRoutingDecision {
                trace_id: "draining-test-barrier".into(),
                approve: false,
                reply,
            })
            .await
            .expect("barrier");
        let _ = timeout(Duration::from_secs(5), response)
            .await
            .expect("barrier processed");
        assert_eq!(executor.starts.load(std::sync::atomic::Ordering::SeqCst), 1);
        assert!(coordinator.has_active_task("draining-task").await);
        executor.release.add_permits(1);
        timeout(Duration::from_secs(5), async {
            loop {
                if matches!(events.recv().await, Ok(CoreEvent::TaskStopped { task_id }) if task_id == "draining-task") {
                    break;
                }
            }
        }).await.expect("stopped");
        assert!(!coordinator.has_active_task("draining-task").await);
    }

    #[test]
    fn dispatch_scope_comes_from_trusted_owner_or_reserved_conversation() {
        use evohime_local_storage::domains::receipts::DispatchTrafficScope;
        let ordinary = crate::core_protocol::ConversationTaskContext {
            conversation_id: "ordinary-chat".into(),
            before_sequence: 0,
        };
        let hive = crate::core_protocol::ConversationTaskContext {
            conversation_id: crate::conversation_event_log::HIVE_SYSTEM_CHAT_ID.into(),
            before_sequence: 0,
        };
        assert_eq!(
            dispatch_scope_for_start(None, None),
            DispatchTrafficScope::Chat
        );
        assert_eq!(
            dispatch_scope_for_start(None, Some(&ordinary)),
            DispatchTrafficScope::Chat
        );
        assert_eq!(
            dispatch_scope_for_start(None, Some(&hive)),
            DispatchTrafficScope::Hive
        );
        assert_eq!(
            dispatch_scope_for_start(Some(DispatchTrafficScope::Hive), None),
            DispatchTrafficScope::Hive
        );
        assert!(!is_trusted_daemon_dispatch(None, Some(&hive)));
        assert!(!is_trusted_daemon_dispatch(
            Some(DispatchTrafficScope::Hive),
            None
        ));
        assert!(!is_trusted_daemon_dispatch(
            Some(DispatchTrafficScope::Hive),
            Some(&ordinary)
        ));
        assert!(is_trusted_daemon_dispatch(
            Some(DispatchTrafficScope::Hive),
            Some(&hive)
        ));
    }

    #[test]
    fn format_goal_iteration_prompt_renders_header_and_criteria() {
        let mut verified = evohime_local_storage::goal::GoalCriterionV1::new(
            "c1",
            evohime_local_storage::goal::GoalCriterionKind::Manual,
            "First step",
        );
        verified.status = evohime_local_storage::goal::GoalCriterionStatus::Verified;
        let pending = evohime_local_storage::goal::GoalCriterionV1::new(
            "c2",
            evohime_local_storage::goal::GoalCriterionKind::Manual,
            "Second step",
        );
        let goal = evohime_local_storage::goal::GoalV1 {
            id: "goal-1".into(),
            version: 1,
            workspace_id: "ws-1".into(),
            chat_id: None,
            objective: "Finish task".into(),
            success_criteria: vec![verified, pending],
            status: evohime_local_storage::goal::GoalStatus::Active,
            progress_summary: String::new(),
            completed_criteria: vec!["c1".into()],
            remaining_criteria: vec!["c2".into()],
            blockers: Vec::new(),
            next_action: None,
            workflow_run_ids: Vec::new(),
            child_run_ids: Vec::new(),
            checkpoint_id: None,
            token_budget: None,
            cost_budget_micros: None,
            continuation_budget: None,
            created_at_ms: 0,
            updated_at_ms: 0,
            created_by: "core".into(),
            updated_by: "core".into(),
            content_hash: String::new(),
        };

        let rendered = format_goal_iteration_prompt("Base prompt", &goal, 0, 0);
        assert!(rendered.starts_with("<active_goal id=\"goal-1\" iteration=\"1/1\">\n"));
        assert!(rendered.contains("Цель: Finish task\nКритерии выполнения:\n- [verified] c1 (First step)\n- [pending] c2 (Second step)\n"));
        assert!(rendered.ends_with("</active_goal>\n\nBase prompt"));

        let first =
            format_goal_continuation_prompt("Base prompt", &goal, 1, 3, Some("Attempt 1 output"));
        assert!(!first.contains("<previous_attempt_summary>"));

        let second =
            format_goal_continuation_prompt("Base prompt", &goal, 2, 3, Some("Attempt 1 output"));
        assert!(second
            .contains("<previous_attempt_summary>\nAttempt 1 output\n</previous_attempt_summary>"));
    }

    #[test]
    fn goal_continuation_completes_second_attempt_without_ledger_or_request_collisions() {
        std::thread::Builder::new()
            .name("evohime-goal-continuation-test".into())
            .stack_size(16 * 1024 * 1024)
            .spawn(|| {
                tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                    .expect("test runtime builds")
                    .block_on(
                        goal_continuation_completes_second_attempt_without_ledger_or_request_collisions_inner(),
                    );
            })
            .expect("test thread starts")
            .join()
            .expect("test thread completes");
    }

    async fn goal_continuation_completes_second_attempt_without_ledger_or_request_collisions_inner()
    {
        use evohime_model_gateway::{
            providers::mock::MockProvider, ChatResult, ModelGateway, NativeToolCall,
        };
        use std::sync::Arc;

        let dir = tempfile::tempdir().expect("tempdir creates");
        let db_path = dir.path().join("events.db");
        let workspace = dir.path().join("workspace");
        std::fs::create_dir_all(&workspace).expect("workspace creates");
        let journal = EventJournal::open(&db_path).expect("journal opens");

        let task_id = "task-cont-success";
        let evidence_ref = format!("{task_id}/read/test-evidence");
        let mut evidence = evohime_context_budget::scratchpad::ScratchpadEntry::draft(
            evidence_ref.clone(),
            task_id,
            "session-cont-success",
            evohime_context_budget::scratchpad::ScratchpadCategory::ToolFindings,
            "The draft audit contains ten findings and a prioritized Markdown list.",
            1,
        );
        evidence.confirm(
            evohime_context_budget::scratchpad::ConfirmationBasis::ToolProvenanceVerified,
            2,
        );
        journal
            .write_scratchpad_entry(&evidence)
            .await
            .expect("tool evidence is stored");

        let goal_id = "goal-cont-1";
        let owner_scope = crate::task_memory::project_scope_id(&workspace.to_string_lossy());
        let goal = evohime_local_storage::goal::GoalV1 {
            id: goal_id.into(),
            version: 1,
            workspace_id: owner_scope,
            chat_id: None,
            objective: "Deliver a top-ten audit in Markdown".into(),
            success_criteria: vec![evohime_local_storage::goal::GoalCriterionV1::new(
                "c1",
                evohime_local_storage::goal::GoalCriterionKind::Manual,
                "Prepare ten prioritized improvements in a Markdown artifact",
            )],
            status: evohime_local_storage::goal::GoalStatus::Active,
            progress_summary: "Initial active goal".into(),
            completed_criteria: Vec::new(),
            remaining_criteria: vec!["c1".into()],
            blockers: Vec::new(),
            next_action: None,
            workflow_run_ids: Vec::new(),
            child_run_ids: Vec::new(),
            checkpoint_id: None,
            token_budget: None,
            cost_budget_micros: None,
            continuation_budget: Some(3),
            created_at_ms: 1,
            updated_at_ms: 1,
            created_by: "core".into(),
            updated_by: "core".into(),
            content_hash: String::new(),
        };
        {
            let db = journal.database().lock().await;
            evohime_local_storage::goal::GoalStore::new(db.connection())
                .create(
                    &goal,
                    crate::goal::GoalCommand::new(
                        "core",
                        "create-goal-cont-1",
                        &crate::sha256_hex(b"create-goal-cont-1"),
                    ),
                )
                .expect("goal creates");
        }

        let provider = MockProvider::with_tool_call_sequence(
            "mock",
            vec![
                // Attempt 1, iteration 0: model finishes without goal_verify, triggering nudge.
                ChatResult {
                    content: "attempt 1 before nudge".into(),
                    ..ChatResult::default()
                },
                // Attempt 1, iteration 1: still finishes without calling goal_verify.
                ChatResult {
                    content: "attempt 1 after nudge".into(),
                    ..ChatResult::default()
                },
                // Attempt 2, iteration 0: model calls goal_verify.
                ChatResult {
                    content: String::new(),
                    tool_calls: vec![NativeToolCall {
                        id: "verify-call-1".into(),
                        name: "goal_verify".into(),
                        arguments: serde_json::json!({
                            "goal_id": goal_id,
                            "criterion_id": "c1",
                            "evidence_ref": evidence_ref,
                            "evidence_summary": "verified on second attempt"
                        })
                        .to_string(),
                    }],
                    ..ChatResult::default()
                },
                // First final answer reports process but omits the requested report.
                ChatResult {
                    content: "Проверка выполнена.".into(),
                    ..ChatResult::default()
                },
                // The structured review detects the omitted deliverable.
                ChatResult {
                    content: serde_json::json!({
                        "complete": false,
                        "reason": "The answer reports process but omits the report.",
                        "missing_requirements": ["Return the top ten improvements in Markdown."]
                    })
                    .to_string(),
                    ..ChatResult::default()
                },
                // The model supplies the requested report after the review nudge.
                ChatResult {
                    content: concat!(
                        "## Топ-10 улучшений\n",
                        "1. Улучшение 1\n",
                        "2. Улучшение 2\n",
                        "3. Улучшение 3\n",
                        "4. Улучшение 4\n",
                        "5. Улучшение 5\n",
                        "6. Улучшение 6\n",
                        "7. Улучшение 7\n",
                        "8. Улучшение 8\n",
                        "9. Улучшение 9\n",
                        "10. Улучшение 10"
                    )
                    .into(),
                    ..ChatResult::default()
                },
                // The second structured review accepts the repaired answer.
                ChatResult {
                    content: serde_json::json!({
                        "complete": true,
                        "reason": "The final answer includes the requested report summary.",
                        "missing_requirements": []
                    })
                    .to_string(),
                    ..ChatResult::default()
                },
            ],
        );
        let permissions = evohime_permissions::PermissionEngine::new();
        permissions
            .set_all_modes(evohime_permissions::PermissionMode::Allow)
            .await;
        let receipt_keys = Arc::new(evohime_receipts::key_lifecycle::ReceiptKeyManager::new(
            dir.path(),
        ));
        {
            let mut db = journal.database().lock().await;
            receipt_keys
                .startup_with_database(db.connection_mut())
                .expect("receipt keys initialize");
        }
        let agent = crate::ToolAgent::new(
            Arc::new(ModelGateway::from_provider(Arc::new(provider))),
            Arc::new(evohime_tool_runtime::ToolRegistry::bootstrap_with_permissions(permissions)),
        )
        .with_journal(journal.clone())
        .with_receipt_keys(receipt_keys);

        let (coordinator, mut events) =
            TaskCoordinator::new_with_journal(8, Some(Arc::new(agent)), journal.clone());
        coordinator
            .dispatch(CoreCommand::StartTask {
                task_id: task_id.into(),
                prompt: "Return the top ten improvements in Markdown.".into(),
                workspace_root: Some(workspace),
                hive_project_root: None,
                hive_project_id: None,
                preferred_route_hint: None,
                conversation: None,
                goal_id: Some(goal_id.into()),
                session_binding: None,
            })
            .await
            .expect("task dispatches");

        let mut observed = Vec::new();
        // Full CI runs many database and runtime fixtures concurrently on Windows.
        // Wait for the terminal event, not a short wall-clock performance target.
        let deadline = tokio::time::Instant::now() + Duration::from_secs(120);
        while tokio::time::Instant::now() < deadline {
            match tokio::time::timeout_at(deadline, events.recv()).await {
                Ok(Ok(event)) => {
                    let is_terminal = matches!(
                        event,
                        CoreEvent::TaskCompleted { .. }
                            | CoreEvent::TaskFailed { .. }
                            | CoreEvent::TaskStopped { .. }
                    );
                    observed.push(event);
                    if is_terminal {
                        break;
                    }
                }
                Ok(Err(tokio::sync::broadcast::error::RecvError::Lagged(_))) => continue,
                Ok(Err(tokio::sync::broadcast::error::RecvError::Closed)) | Err(_) => break,
            }
        }
        while let Ok(event) = events.try_recv() {
            observed.push(event);
        }

        let completed_count = observed
            .iter()
            .filter(|e| matches!(e, CoreEvent::TaskCompleted { .. }))
            .count();
        let failed_count = observed
            .iter()
            .filter(|e| matches!(e, CoreEvent::TaskFailed { .. }))
            .count();
        assert_eq!(completed_count, 1, "events={observed:?}");
        assert_eq!(failed_count, 0, "events={observed:?}");
        assert!(
            !observed.iter().any(|e| matches!(
                e,
                CoreEvent::AssistantDelta { content, .. }
                    if content.contains("attempt 1 before nudge")
                        || content.contains("attempt 1 after nudge")
            )),
            "intermediate report was published: {observed:?}"
        );
        assert!(observed.iter().any(|e| matches!(
            e,
            CoreEvent::TaskCompleted { final_message, .. }
                if final_message
                    == concat!(
                        "## Топ-10 улучшений\n",
                        "1. Улучшение 1\n",
                        "2. Улучшение 2\n",
                        "3. Улучшение 3\n",
                        "4. Улучшение 4\n",
                        "5. Улучшение 5\n",
                        "6. Улучшение 6\n",
                        "7. Улучшение 7\n",
                        "8. Улучшение 8\n",
                        "9. Улучшение 9\n",
                        "10. Улучшение 10"
                    )
        )));
        let db = journal.database().lock().await;
        let stored_goal = evohime_local_storage::goal::GoalStore::new(db.connection())
            .get(goal_id)
            .expect("goal queries")
            .expect("goal exists");
        assert_eq!(
            stored_goal.status,
            evohime_local_storage::goal::GoalStatus::Completed
        );

        let request_ids: Vec<String> = db
            .connection()
            .prepare("SELECT logical_request_id FROM model_requests WHERE logical_request_id LIKE ?1 ORDER BY rowid ASC")
            .expect("prepare model_requests")
            .query_map([format!("{task_id}:%")], |row| row.get(0))
            .expect("query model_requests")
            .collect::<Result<Vec<_>, _>>()
            .expect("collect model_requests");
        assert!(
            request_ids.len() >= 5,
            "expected distinct requests for both attempts and delivery review: {request_ids:?}"
        );
        let unique_request_ids = request_ids
            .iter()
            .collect::<std::collections::BTreeSet<_>>();
        assert_eq!(
            unique_request_ids.len(),
            request_ids.len(),
            "model request IDs must not collide: {request_ids:?}"
        );

        let chat_dispatches: i64 = db.connection().query_row(
            "SELECT COUNT(*) FROM model_requests WHERE logical_request_id LIKE ?1 AND dispatch_scope='chat'
             AND dispatch_route='default' AND dispatch_provider='mock' AND dispatch_model IS NOT NULL AND dispatch_at IS NOT NULL",
            [format!("{task_id}:%")],
            |row| row.get(0),
        ).expect("count scoped Core dispatch markers");
        assert!(
            chat_dispatches >= 2,
            "both continuation attempts must carry chat scope"
        );
        let ledger_count: i64 = db
            .connection()
            .query_row(
                "SELECT COUNT(*) FROM context_ledger WHERE task_id = ?1",
                [task_id],
                |row| row.get(0),
            )
            .expect("count context_ledger");
        assert!(ledger_count >= 3, "ledger_count={ledger_count}");
    }

    #[test]
    fn goal_continuation_failure_on_second_attempt_emits_single_terminal_failure() {
        std::thread::Builder::new()
            .name("evohime-goal-continuation-fail-test".into())
            .stack_size(16 * 1024 * 1024)
            .spawn(|| {
                tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                    .expect("test runtime builds")
                    .block_on(
                        async {
                            goal_continuation_failure_on_second_attempt_emits_single_terminal_failure_inner(false).await;
                            goal_continuation_failure_on_second_attempt_emits_single_terminal_failure_inner(true).await;
                        },
                    );
            })
            .expect("test thread starts")
            .join()
            .expect("test thread completes");
    }

    async fn goal_continuation_failure_on_second_attempt_emits_single_terminal_failure_inner(
        hard_budget: bool,
    ) {
        use std::sync::atomic::{AtomicU32, Ordering};
        use std::sync::Arc;

        struct FailOnSecondAttemptExecutor {
            attempts: Arc<AtomicU32>,
            hard_budget: bool,
        }

        impl crate::TaskExecutor for FailOnSecondAttemptExecutor {
            fn execute(
                &self,
                _task_id: String,
                _prompt: String,
                _cancellation: tokio_util::sync::CancellationToken,
                _events: crate::EventSink,
            ) -> futures_util::future::BoxFuture<'static, Result<String, crate::AgentRunError>>
            {
                Box::pin(async { Ok("unused".into()) })
            }

            fn execute_in_conversation(
                &self,
                _task_id: String,
                prompt: String,
                _workspace_root: std::path::PathBuf,
                context: crate::ConversationExecutionContext,
                _cancellation: tokio_util::sync::CancellationToken,
                _events: crate::EventSink,
            ) -> futures_util::future::BoxFuture<'static, Result<String, crate::AgentRunError>>
            {
                let attempt = self.attempts.fetch_add(1, Ordering::SeqCst) + 1;
                let hard_budget = self.hard_budget;
                Box::pin(async move {
                    assert!(context.defer_completion_event);
                    assert_eq!(
                        context.dispatch_traffic_scope,
                        evohime_local_storage::domains::receipts::DispatchTrafficScope::Chat
                    );
                    assert_eq!(context.continuation_attempt, Some(attempt));
                    if attempt == 1 {
                        let terminal = if hard_budget {
                            crate::core_protocol::TASK_TERMINAL_BUDGET_EXHAUSTED
                        } else {
                            crate::core_protocol::TASK_TERMINAL_PARTIAL
                        };
                        context
                            .completion_status
                            .as_ref()
                            .expect("attempt observer")
                            .set(Some(terminal))
                            .expect("set outcome");
                        Ok("first attempt partial".into())
                    } else {
                        assert!(prompt.contains("first attempt partial"));
                        Err(crate::AgentRunError::Internal(
                            "repeated failure on attempt 2".into(),
                        ))
                    }
                })
            }
        }

        let dir = tempfile::tempdir().expect("tempdir creates");
        let db_path = dir.path().join("events.db");
        let workspace = dir.path().join("workspace");
        std::fs::create_dir_all(&workspace).expect("workspace creates");
        let journal = EventJournal::open(&db_path).expect("journal opens");

        let goal_id = "goal-fail-2";
        let owner_scope = crate::task_memory::project_scope_id(&workspace.to_string_lossy());
        let goal = evohime_local_storage::goal::GoalV1 {
            id: goal_id.into(),
            version: 1,
            workspace_id: owner_scope,
            chat_id: None,
            objective: "Should fail cleanly on attempt 2".into(),
            success_criteria: vec![evohime_local_storage::goal::GoalCriterionV1::new(
                "c1",
                evohime_local_storage::goal::GoalCriterionKind::Manual,
                "Criterion",
            )],
            status: evohime_local_storage::goal::GoalStatus::Active,
            progress_summary: "Initial active goal".into(),
            completed_criteria: Vec::new(),
            remaining_criteria: vec!["c1".into()],
            blockers: Vec::new(),
            next_action: None,
            workflow_run_ids: Vec::new(),
            child_run_ids: Vec::new(),
            checkpoint_id: None,
            token_budget: None,
            cost_budget_micros: None,
            continuation_budget: Some(3),
            created_at_ms: 1,
            updated_at_ms: 1,
            created_by: "core".into(),
            updated_by: "core".into(),
            content_hash: String::new(),
        };
        {
            let db = journal.database().lock().await;
            evohime_local_storage::goal::GoalStore::new(db.connection())
                .create(
                    &goal,
                    crate::goal::GoalCommand::new(
                        "core",
                        "create-goal-fail-2",
                        &crate::sha256_hex(b"create-goal-fail-2"),
                    ),
                )
                .expect("goal creates");
        }

        let executor = Arc::new(FailOnSecondAttemptExecutor {
            attempts: Arc::new(AtomicU32::new(0)),
            hard_budget,
        });
        let attempts = Arc::clone(&executor.attempts);
        let (coordinator, mut events) =
            TaskCoordinator::new_with_journal(8, Some(executor), journal.clone());
        coordinator
            .dispatch(CoreCommand::StartTask {
                task_id: "task-cont-fail".into(),
                prompt: "Run failing continuation".into(),
                workspace_root: Some(workspace),
                hive_project_root: None,
                hive_project_id: None,
                preferred_route_hint: None,
                conversation: None,
                goal_id: Some(goal_id.into()),
                session_binding: None,
            })
            .await
            .expect("task dispatches");

        let mut observed = Vec::new();
        // Full CI runs many database and runtime fixtures concurrently on Windows.
        // Wait for the terminal event, not a short wall-clock performance target.
        let deadline = tokio::time::Instant::now() + Duration::from_secs(120);
        while tokio::time::Instant::now() < deadline {
            match tokio::time::timeout_at(deadline, events.recv()).await {
                Ok(Ok(event)) => {
                    let is_terminal = matches!(
                        event,
                        CoreEvent::TaskCompleted { .. }
                            | CoreEvent::TaskFailed { .. }
                            | CoreEvent::TaskStopped { .. }
                    );
                    observed.push(event);
                    if is_terminal {
                        break;
                    }
                }
                Ok(Err(tokio::sync::broadcast::error::RecvError::Lagged(_))) => continue,
                Ok(Err(tokio::sync::broadcast::error::RecvError::Closed)) | Err(_) => break,
            }
        }
        while let Ok(event) = events.try_recv() {
            observed.push(event);
        }

        assert_eq!(
            attempts.load(Ordering::SeqCst),
            if hard_budget { 1 } else { 2 },
            "executor attempts did not complete as expected; events={observed:?}"
        );
        assert_eq!(
            observed
                .iter()
                .filter(|e| matches!(e, CoreEvent::TaskCompleted { .. }))
                .count(),
            if hard_budget { 1 } else { 0 },
            "events={observed:?}"
        );
        assert_eq!(
            observed
                .iter()
                .filter(|e| matches!(e, CoreEvent::TaskFailed { .. }))
                .count(),
            if hard_budget { 0 } else { 1 },
            "events={observed:?}"
        );
        let db = journal.database().lock().await;
        let (state, result): (String, Vec<u8>) = db
            .connection()
            .query_row(
                "SELECT state,result_json FROM continuation_attempts WHERE attempt_index=1",
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .expect("first attempt persisted");
        assert_eq!(state, "failed");
        let result: serde_json::Value = serde_json::from_slice(&result).expect("attempt result");
        assert_eq!(result["success"], false);
        assert_eq!(result["report_preview"], "first attempt partial");
        assert!(
            !observed.iter().any(|e| matches!(
                e,
                CoreEvent::AssistantDelta { content, .. }
                    if content.contains("first attempt partial")
            )),
            "intermediate report was published: {observed:?}"
        );
        if hard_budget {
            assert_eq!(
                result["terminal_status"],
                crate::core_protocol::TASK_TERMINAL_BUDGET_EXHAUSTED
            );
            assert!(observed.iter().any(|e| matches!(
                e,
                CoreEvent::TaskCompleted {
                    terminal_status: Some(crate::core_protocol::TASK_TERMINAL_BUDGET_EXHAUSTED),
                    ..
                }
            )));
        } else {
            assert_eq!(
                result["terminal_status"],
                crate::core_protocol::TASK_TERMINAL_PARTIAL
            );
        }
    }

    #[test]
    fn goal_created_during_first_attempt_continues_without_model_request_collision() {
        std::thread::Builder::new()
            .name("evohime-goal-dynamic-create-test".into())
            .stack_size(16 * 1024 * 1024)
            .spawn(|| {
                tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                    .expect("test runtime builds")
                    .block_on(
                        goal_created_during_first_attempt_continues_without_model_request_collision_inner(),
                    );
            })
            .expect("test thread starts")
            .join()
            .expect("test thread completes");
    }

    async fn goal_created_during_first_attempt_continues_without_model_request_collision_inner() {
        use evohime_model_gateway::{providers::mock::MockProvider, ChatResult, ModelGateway};
        use std::sync::Arc;

        struct DynamicGoalExecutor {
            agent: Arc<crate::ToolAgent>,
            journal: EventJournal,
            workspace: PathBuf,
        }

        impl crate::TaskExecutor for DynamicGoalExecutor {
            fn execute(
                &self,
                _task_id: String,
                _prompt: String,
                _cancellation: tokio_util::sync::CancellationToken,
                _events: crate::EventSink,
            ) -> futures_util::future::BoxFuture<'static, Result<String, crate::AgentRunError>>
            {
                Box::pin(async { Ok("unused".into()) })
            }

            fn execute_in_conversation(
                &self,
                task_id: String,
                prompt: String,
                workspace_root: std::path::PathBuf,
                context: crate::ConversationExecutionContext,
                cancellation: tokio_util::sync::CancellationToken,
                events: crate::EventSink,
            ) -> futures_util::future::BoxFuture<'static, Result<String, crate::AgentRunError>>
            {
                let agent = self.agent.clone();
                let journal = self.journal.clone();
                let workspace = self.workspace.clone();
                Box::pin(async move {
                    let is_first_attempt = context.continuation_attempt.is_none();
                    let result = agent
                        .execute_in_conversation(
                            task_id.clone(),
                            prompt,
                            workspace_root,
                            context,
                            cancellation,
                            events,
                        )
                        .await?;
                    let goal_id = "goal-dynamic-1";
                    if is_first_attempt {
                        let owner_scope =
                            crate::task_memory::project_scope_id(&workspace.to_string_lossy());
                        let goal = evohime_local_storage::goal::GoalV1 {
                            id: goal_id.into(),
                            version: 1,
                            workspace_id: owner_scope,
                            chat_id: None,
                            objective: "Complete dynamic criterion c1".into(),
                            success_criteria: vec![
                                evohime_local_storage::goal::GoalCriterionV1::new(
                                    "c1",
                                    evohime_local_storage::goal::GoalCriterionKind::Manual,
                                    "Verify c1",
                                ),
                            ],
                            status: evohime_local_storage::goal::GoalStatus::Active,
                            progress_summary: "Created during first attempt".into(),
                            completed_criteria: Vec::new(),
                            remaining_criteria: vec!["c1".into()],
                            blockers: Vec::new(),
                            next_action: None,
                            workflow_run_ids: Vec::new(),
                            child_run_ids: Vec::new(),
                            checkpoint_id: None,
                            token_budget: None,
                            cost_budget_micros: None,
                            continuation_budget: Some(3),
                            created_at_ms: 1,
                            updated_at_ms: 1,
                            created_by: "agent".into(),
                            updated_by: "agent".into(),
                            content_hash: String::new(),
                        };
                        let db = journal.database().lock().await;
                        evohime_local_storage::goal::GoalStore::new(db.connection())
                            .create(
                                &goal,
                                crate::goal::GoalCommand::new(
                                    "agent",
                                    "create-goal-dynamic-1",
                                    &crate::sha256_hex(b"create-goal-dynamic-1"),
                                ),
                            )
                            .expect("dynamic goal creates");
                        drop(db);
                        ensure_goal_continuation_run(&journal, &task_id, &workspace, goal_id).await;
                    } else {
                        let db = journal.database().lock().await;
                        evohime_local_storage::goal::GoalStore::new(db.connection())
                            .verify_criterion(
                                goal_id,
                                1,
                                evohime_local_storage::goal::GoalCriterionEvidence {
                                    criterion_id: "c1",
                                    evidence_ref: "verified-on-second-attempt",
                                    verifier_id: "agent",
                                    verifier_version: "1",
                                },
                                crate::goal::GoalCommand::new(
                                    "agent",
                                    "verify-goal-dynamic-1",
                                    &crate::sha256_hex(b"verify-goal-dynamic-1"),
                                ),
                            )
                            .expect("dynamic goal verifies");
                    }
                    Ok(result)
                })
            }
        }

        let dir = tempfile::tempdir().expect("tempdir creates");
        let db_path = dir.path().join("events.db");
        let workspace = dir.path().join("workspace");
        std::fs::create_dir_all(&workspace).expect("workspace creates");
        let journal = EventJournal::open(&db_path).expect("journal opens");

        let provider = MockProvider::with_tool_call_sequence(
            "mock",
            vec![
                ChatResult {
                    content: "attempt 1 created goal".into(),
                    ..ChatResult::default()
                },
                ChatResult {
                    content: "goal completed after dynamic creation".into(),
                    ..ChatResult::default()
                },
            ],
        );
        let permissions = evohime_permissions::PermissionEngine::new();
        permissions
            .set_all_modes(evohime_permissions::PermissionMode::Allow)
            .await;
        let receipt_keys = Arc::new(evohime_receipts::key_lifecycle::ReceiptKeyManager::new(
            dir.path(),
        ));
        {
            let mut db = journal.database().lock().await;
            receipt_keys
                .startup_with_database(db.connection_mut())
                .expect("receipt keys initialize");
        }
        let agent = Arc::new(
            crate::ToolAgent::new(
                Arc::new(ModelGateway::from_provider(Arc::new(provider))),
                Arc::new(
                    evohime_tool_runtime::ToolRegistry::bootstrap_with_permissions(permissions),
                ),
            )
            .with_journal(journal.clone())
            .with_receipt_keys(receipt_keys),
        );
        let executor: Arc<dyn TaskExecutor> = Arc::new(DynamicGoalExecutor {
            agent,
            journal: journal.clone(),
            workspace: workspace.clone(),
        });

        let (coordinator, mut events) =
            TaskCoordinator::new_with_journal(8, Some(executor), journal.clone());
        let task_id = "task-dynamic-goal";
        coordinator
            .dispatch(CoreCommand::StartTask {
                task_id: task_id.into(),
                prompt: "Create a goal and finish it".into(),
                workspace_root: Some(workspace),
                hive_project_root: None,
                hive_project_id: None,
                preferred_route_hint: None,
                conversation: None,
                goal_id: None,
                session_binding: None,
            })
            .await
            .expect("task dispatches");

        let mut observed = Vec::new();
        let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
        while tokio::time::Instant::now() < deadline {
            match tokio::time::timeout_at(deadline, events.recv()).await {
                Ok(Ok(event)) => {
                    let is_terminal = matches!(
                        event,
                        CoreEvent::TaskCompleted { .. }
                            | CoreEvent::TaskFailed { .. }
                            | CoreEvent::TaskStopped { .. }
                    );
                    observed.push(event);
                    if is_terminal {
                        break;
                    }
                }
                Ok(Err(tokio::sync::broadcast::error::RecvError::Lagged(_))) => continue,
                Ok(Err(tokio::sync::broadcast::error::RecvError::Closed)) | Err(_) => break,
            }
        }
        while let Ok(event) = events.try_recv() {
            observed.push(event);
        }

        assert_eq!(
            observed
                .iter()
                .filter(|e| matches!(e, CoreEvent::TaskCompleted { .. }))
                .count(),
            1,
            "events={observed:?}"
        );
        assert_eq!(
            observed
                .iter()
                .filter(|e| matches!(e, CoreEvent::TaskFailed { .. }))
                .count(),
            0,
            "events={observed:?}"
        );

        assert!(
            !observed.iter().any(|e| matches!(
                e,
                CoreEvent::AssistantDelta { content, .. }
                    if content.contains("attempt 1 created goal")
            )),
            "dynamic goal report was published: {observed:?}"
        );

        let db = journal.database().lock().await;
        let request_ids: Vec<String> = db
            .connection()
            .prepare("SELECT logical_request_id FROM model_requests WHERE logical_request_id LIKE ?1 ORDER BY rowid ASC")
            .expect("prepare model_requests")
            .query_map([format!("{task_id}:%")], |row| row.get(0))
            .expect("query model_requests")
            .collect::<Result<Vec<_>, _>>()
            .expect("collect model_requests");
        assert!(
            request_ids
                .iter()
                .any(|id| id == &format!("{task_id}:{task_id}-0")),
            "request_ids={request_ids:?}"
        );
        assert!(
            request_ids
                .iter()
                .any(|id| id == &format!("{task_id}:{task_id}-c2-0")),
            "request_ids={request_ids:?}"
        );
    }

    #[tokio::test]
    async fn task_failed_reports_human_readable_error() {
        let (event_tx, mut event_rx) = tokio::sync::mpsc::channel(16);
        let events = EventSink::new(event_tx);

        // A regular workspace chat must not speak as the Hive Queen.
        emit_task_failed(
            &events,
            "task-perm".into(),
            "permission_denied".into(),
            false,
        )
        .await;
        let perm_delta = event_rx.recv().await.expect("perm assistant delta");
        let perm_failed = event_rx.recv().await.expect("perm task failed");
        match perm_delta {
            CoreEvent::AssistantDelta { task_id, content } => {
                assert_eq!(task_id, "task-perm");
                assert!(content.contains("Ева:"));
                assert!(!content.contains("Королева Ева:"));
                assert!(content.contains("У меня нет прав"));
            }
            other => panic!("expected AssistantDelta, got {other:?}"),
        }
        assert!(matches!(
            perm_failed,
            CoreEvent::TaskFailed { ref task_id, .. } if task_id == "task-perm"
        ));

        emit_task_failed(
            &events,
            "task-rate".into(),
            "provider rate limit reached".into(),
            false,
        )
        .await;
        let rate_delta = event_rx.recv().await.expect("rate assistant delta");
        let rate_failed = event_rx.recv().await.expect("rate task failed");
        match rate_delta {
            CoreEvent::AssistantDelta { task_id, content } => {
                assert_eq!(task_id, "task-rate");
                assert!(content.contains("Ева: Не удалось выполнить задачу."));
                assert!(!content.contains("Королева Ева:"));
                assert!(content.contains("provider rate limit reached"));
            }
            other => panic!("expected AssistantDelta, got {other:?}"),
        }
        assert!(matches!(
            rate_failed,
            CoreEvent::TaskFailed { ref task_id, .. } if task_id == "task-rate"
        ));

        // Hive-owned work keeps the Queen persona.
        emit_task_failed(
            &events,
            "task-queen".into(),
            "provider rate limit reached".into(),
            true,
        )
        .await;
        let queen_delta = event_rx.recv().await.expect("queen assistant delta");
        let queen_failed = event_rx.recv().await.expect("queen task failed");
        match queen_delta {
            CoreEvent::AssistantDelta { task_id, content } => {
                assert_eq!(task_id, "task-queen");
                assert!(content.contains("Королева Ева: Я не смогла выполнить задачу."));
                assert!(content.contains("provider rate limit reached"));
            }
            other => panic!("expected AssistantDelta, got {other:?}"),
        }
        assert!(matches!(
            queen_failed,
            CoreEvent::TaskFailed { ref task_id, .. } if task_id == "task-queen"
        ));
    }

    #[test]
    fn rout_defaults_to_free_model() {
        let route = evohime_model_gateway::ModelRouteConfig::openai_compatible(
            "rout-key",
            "https://api.rout.my/v1",
            "",
        )
        .with_provider_profile(evohime_model_gateway::ProviderProfileId::Rout, None);

        assert_eq!(route.literouter.model, "openai/gpt-6-luna");
        assert_eq!(
            route.literouter.model,
            evohime_model_gateway::ROUT_DEFAULT_FREE_MODEL
        );
    }

    #[test]
    fn budget_continuation_eligibility_excludes_foreign_lifecycles() {
        use super::budget_continuation_eligible;
        // An ordinary journalled task dispatch is eligible for exactly one
        // bounded automatic continuation after a typed `budget_exhausted`.
        assert!(budget_continuation_eligible(
            true, false, false, false, false
        ));
        // Without a journal there is no durable state to adopt a continuation.
        assert!(!budget_continuation_eligible(
            false, false, false, false, false
        ));
        // Queen and Hive keep their own lifecycles, goal tasks follow the goal
        // policy, and standalone chats close with the answer.
        assert!(!budget_continuation_eligible(
            true, true, false, false, false
        ));
        assert!(!budget_continuation_eligible(
            true, false, true, false, false
        ));
        assert!(!budget_continuation_eligible(
            true, false, false, true, false
        ));
        assert!(!budget_continuation_eligible(
            true, false, false, false, true
        ));
    }

    #[test]
    fn task_continuation_prompt_preserves_checkpoint_and_bounds_summary() {
        use super::format_task_continuation_prompt;
        let base = "Исправь баг в парсере и обнови тесты.";
        let prompt = format_task_continuation_prompt(
            base,
            2,
            2,
            Some("Промежуточный итог: найдена причина."),
        );
        assert!(prompt.starts_with(base));
        assert!(prompt.contains("<task_checkpoint attempt=\"2/2\">"));
        assert!(prompt.contains("исчерпала бюджет итераций"));
        assert!(prompt.contains("не провал задачи"));
        assert!(prompt.contains("<previous_attempt_summary>"));
        assert!(prompt.contains("Промежуточный итог: найдена причина."));
        // The preserved result stays bounded inside the prompt.
        let long = "x".repeat(2_000);
        let prompt = format_task_continuation_prompt(base, 2, 2, Some(long.as_str()));
        let open = "<previous_attempt_summary>\n";
        let close = "\n</previous_attempt_summary>";
        let start = prompt.find(open).expect("summary opens") + open.len();
        let end = prompt.rfind(close).expect("summary closes");
        assert_eq!(prompt[start..end].chars().count(), 1_200);
        // Without a previous result no summary block appears.
        let prompt = format_task_continuation_prompt(base, 2, 2, None);
        assert!(!prompt.contains("<previous_attempt_summary>"));
        assert!(prompt.starts_with(base));
        assert!(prompt.contains("<task_checkpoint attempt=\"2/2\">"));
    }

    #[test]
    fn ordinary_budget_continuation_does_not_publish_attempt_report() {
        std::thread::Builder::new()
            .name("ordinary-continuation-report-test".into())
            .stack_size(16 * 1024 * 1024)
            .spawn(|| {
                tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                    .expect("test runtime builds")
                    .block_on(ordinary_budget_continuation_does_not_publish_attempt_report_inner());
            })
            .expect("test thread starts")
            .join()
            .expect("test thread completes");
    }

    async fn ordinary_budget_continuation_does_not_publish_attempt_report_inner() {
        use std::sync::atomic::{AtomicU32, Ordering};

        struct Executor {
            attempts: Arc<AtomicU32>,
        }

        impl crate::TaskExecutor for Executor {
            fn execute(
                &self,
                _task_id: String,
                _prompt: String,
                _cancellation: tokio_util::sync::CancellationToken,
                _events: crate::EventSink,
            ) -> futures_util::future::BoxFuture<'static, Result<String, crate::AgentRunError>>
            {
                Box::pin(async { unreachable!("conversation route required") })
            }

            fn execute_in_conversation(
                &self,
                task_id: String,
                prompt: String,
                _workspace_root: std::path::PathBuf,
                context: crate::ConversationExecutionContext,
                _cancellation: tokio_util::sync::CancellationToken,
                events: crate::EventSink,
            ) -> futures_util::future::BoxFuture<'static, Result<String, crate::AgentRunError>>
            {
                let attempt = self.attempts.fetch_add(1, Ordering::SeqCst) + 1;
                Box::pin(async move {
                    assert!(context.defer_budget_exhausted_completion);
                    let status = context
                        .completion_status
                        .as_ref()
                        .expect("attempt observer");
                    match attempt {
                        1 => {
                            assert!(!context.defer_completion_event);
                            assert_eq!(context.continuation_attempt, None);
                            let _ = events
                                .send(CoreEvent::AssistantDelta {
                                    task_id,
                                    content: "PUBLIC_STATUS".into(),
                                })
                                .await;
                            status
                                .set(Some(crate::core_protocol::TASK_TERMINAL_BUDGET_EXHAUSTED))
                                .expect("set outcome");
                            Ok("INTERMEDIATE_REPORT".into())
                        }
                        2 => {
                            assert!(context.defer_completion_event);
                            assert_eq!(context.continuation_attempt, Some(2));
                            assert!(prompt.contains("INTERMEDIATE_REPORT"));
                            status.set(None).expect("set outcome");
                            Ok("FINAL_REPORT".into())
                        }
                        _ => panic!("unexpected continuation"),
                    }
                })
            }
        }

        let dir = tempfile::tempdir().expect("tempdir creates");
        let workspace = dir.path().join("workspace");
        std::fs::create_dir_all(&workspace).expect("workspace creates");
        let journal = EventJournal::open(dir.path().join("events.db")).expect("journal opens");
        let attempts = Arc::new(AtomicU32::new(0));
        let executor = Arc::new(Executor {
            attempts: attempts.clone(),
        });
        let (coordinator, mut events) =
            TaskCoordinator::new_with_journal(8, Some(executor), journal.clone());
        let task_id = "ordinary-continuation-report";
        coordinator
            .dispatch(CoreCommand::StartTask {
                task_id: task_id.into(),
                prompt: "Complete the requested project task".into(),
                workspace_root: Some(workspace),
                hive_project_root: None,
                hive_project_id: None,
                preferred_route_hint: None,
                conversation: None,
                goal_id: None,
                session_binding: None,
            })
            .await
            .expect("task dispatches");

        let mut observed = Vec::new();
        let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
        while tokio::time::Instant::now() < deadline {
            match tokio::time::timeout_at(deadline, events.recv()).await {
                Ok(Ok(event)) => {
                    let is_terminal = matches!(
                        event,
                        CoreEvent::TaskCompleted { .. }
                            | CoreEvent::TaskFailed { .. }
                            | CoreEvent::TaskStopped { .. }
                    );
                    observed.push(event);
                    if is_terminal {
                        break;
                    }
                }
                Ok(Err(tokio::sync::broadcast::error::RecvError::Lagged(_))) => continue,
                Ok(Err(tokio::sync::broadcast::error::RecvError::Closed)) | Err(_) => break,
            }
        }
        while let Ok(event) = events.try_recv() {
            observed.push(event);
        }

        assert_eq!(attempts.load(Ordering::SeqCst), 2);
        let deltas: Vec<&str> = observed
            .iter()
            .filter_map(|event| match event {
                CoreEvent::AssistantDelta { content, .. } => Some(content.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(deltas, ["PUBLIC_STATUS"]);
        let completions: Vec<_> = observed
            .iter()
            .filter_map(|event| match event {
                CoreEvent::TaskCompleted {
                    final_message,
                    terminal_status,
                    ..
                } => Some((final_message.as_str(), *terminal_status)),
                _ => None,
            })
            .collect();
        assert_eq!(completions, [("FINAL_REPORT", None)]);
        assert!(!observed.iter().any(|event| matches!(
            event,
            CoreEvent::TaskFailed { .. } | CoreEvent::TaskStopped { .. }
        )));
        let db = journal.database().lock().await;
        let result: Vec<u8> = db
            .connection()
            .query_row(
                "SELECT result_json FROM continuation_attempts WHERE attempt_index=1",
                [],
                |row| row.get(0),
            )
            .expect("first attempt recorded");
        let result: serde_json::Value = serde_json::from_slice(&result).expect("attempt result");
        assert_eq!(result["report_preview"], "INTERMEDIATE_REPORT");
        assert_eq!(result["terminal_status"], "budget_exhausted");
    }

    #[tokio::test]
    async fn task_continuation_run_is_bounded_goal_free_and_adoptable() {
        let dir = tempfile::tempdir().expect("tempdir creates");
        let db_path = dir.path().join("core-state.db");
        let journal = EventJournal::open(&db_path).expect("journal opens");
        let workspace = dir.path().join("workspace");
        std::fs::create_dir_all(&workspace).expect("workspace creates");
        let task_id = "task-continuation-unit";
        // Adoption is idempotent: a repeated handoff never duplicates the run.
        assert!(super::ensure_task_continuation_run(&journal, task_id, &workspace, None).await);
        assert!(super::ensure_task_continuation_run(&journal, task_id, &workspace, None).await);
        let (run, policy) = super::load_continuation_context(&journal, task_id)
            .await
            .expect("continuation context loads");
        assert_eq!(policy.linked_goal_id, None);
        assert!(policy.gates.is_empty());
        // Exactly one automatic resume beyond the exhausted first attempt;
        // routing enforces BudgetLimited on any further exhaustion.
        assert_eq!(policy.budget.max_continuations, 2);
        assert_eq!(run.max_continuations, 2);
        assert_eq!(run.continuation_index, 0);
        assert_eq!(run.goal_id, None);
        policy.validate().expect("sealed policy validates");
    }
}
