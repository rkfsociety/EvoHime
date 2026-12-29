use super::*;

const MAX_MODEL_HISTORY_MESSAGES: usize = 40;
const MAX_MODEL_HISTORY_BYTES: usize = 64 * 1024;

// Older Hive chats may contain the request without its decision. ResolveApproval
// records the decision under the approval ID even without a task binding.
// Annotate the renderer copy only. Dropping events would break sequence continuity.
fn mark_resolved_hive_approvals(
    connection: &rusqlite::Connection,
    mut page: evohime_local_storage::domains::audit::ConversationEventPage,
) -> Result<evohime_local_storage::domains::audit::ConversationEventPage, StorageError> {
    for event in &mut page.events {
        if event.kind != "approval_required"
            || event.conversation_id != crate::conversation_event_log::HIVE_SYSTEM_CHAT_ID
        {
            continue;
        }
        let Ok(mut payload) = serde_json::from_slice::<serde_json::Value>(&event.renderer_payload)
        else {
            // Leave malformed events to the existing renderer validation.
            continue;
        };
        let Some(id) = payload["approval_id"].as_str().filter(|id| !id.is_empty()) else {
            continue;
        };
        let resolved: bool = connection.query_row(
            "SELECT EXISTS(SELECT 1 FROM events WHERE task_id = ?1 AND event_type = 'approval.decision')",
            [id],
            |row| row.get(0),
        )?;
        if resolved {
            payload["resolved"] = serde_json::Value::Bool(true);
            event.renderer_payload = serde_json::to_vec(&payload)?;
        }
    }
    Ok(page)
}

impl EventJournal {
    /// Очистка task-scoped scratchpad вместе с закреплениями задачи.
    pub async fn clear_task_scratchpad(&self, task_id: &str) -> Result<usize, StorageError> {
        let database = self.database.lock().await;
        let commands = evohime_local_storage::context_command_store::ContextCommandStore::new(
            database.connection(),
        );
        commands.check_rate_limit(
            task_id,
            "clear_task_scratchpad",
            task_memory::now_millis() as i64,
        )?;
        let store =
            evohime_local_storage::scratchpad_store::ScratchpadStore::new(database.connection());
        let removed = store.clear_task(task_id)?;
        commands.clear_task(task_id, task_memory::now_millis() as i64)?;
        Ok(removed)
    }

    /// Atomically accepts one outgoing message into the Core-owned
    /// conversation log before the task is dispatched. A retry with the same
    /// client id returns the original event and task binding; conflicting
    /// content fails closed.
    pub async fn accept_conversation_message(
        &self,
        conversation_id: &str,
        workspace_id: &str,
        task_id: &str,
        client_message_id: &str,
        content: &str,
    ) -> Result<
        (
            evohime_local_storage::domains::audit::MessageAcceptance,
            i64,
        ),
        StorageError,
    > {
        use sha2::{Digest, Sha256};

        let draft = crate::conversation_event_log::user_message_draft(content)
            .map_err(|error| StorageError::InvalidInput(error.to_string()))?;
        let content_hash = hex::encode(Sha256::digest(content.as_bytes()));
        let database = self.database.lock().await;
        if crate::local_assistant_chat_lifecycle::admission_fenced(
            database.connection(),
            Some(conversation_id),
            task_id,
        )? {
            return Err(StorageError::InvalidInput(
                "chat lifecycle reconciliation required".into(),
            ));
        }
        if (crate::ordinary_chat_turn_queue::ordinary_chat_id(conversation_id)
            || crate::local_assistant_followup::chat_seed(conversation_id).is_some())
            && crate::ordinary_chat_turn_queue::has_unsettled(
                database.connection(),
                conversation_id,
            )?
        {
            return Err(StorageError::InvalidInput(
                "ordinary chat queue pending".into(),
            ));
        }
        let acceptance = evohime_local_storage::domains::audit::accept_message(
            database.connection(),
            evohime_local_storage::domains::audit::AcceptMessageInput {
                conversation_id,
                workspace_id,
                task_id,
                client_message_id,
                authoritative_payload: &draft.authoritative_payload,
                renderer_payload: &draft.renderer_payload,
                content_hash: &content_hash,
                timestamp_ms: task_memory::now_millis() as i64,
            },
        )?;
        let renderer = crate::conversation_event_log::renderer_event(&acceptance.event)
            .map_err(|error| StorageError::InvalidInput(error.to_string()))?;
        let delivery_sequence = database.append_event(
            task_id,
            "conversation.event",
            &serde_json::to_vec(&renderer)?,
        )?;
        Ok((acceptance, delivery_sequence))
    }

    /// Loads bounded prior messages of a stable Hive role-agent session.
    ///
    /// The session is project- and role-scoped, not task-scoped: every
    /// delegation of the same role sees the finalized prompts and answers of
    /// the previous delegations instead of starting from an empty history.
    ///
    /// # Errors
    ///
    /// Returns [`StorageError`] when the conversation history cannot be read.
    pub async fn hive_agent_history(
        &self,
        conversation_id: &str,
    ) -> Result<Vec<evohime_model_gateway::providers::ChatMessage>, StorageError> {
        match self
            .model_conversation_history_before(conversation_id, i64::MAX as u64)
            .await
        {
            Ok(history) => Ok(history),
            Err(StorageError::ConversationEventLog(
                evohime_local_storage::domains::audit::ConversationStoreError::ConversationNotFound,
            )) => Ok(Vec::new()),
            Err(error) => Err(error),
        }
    }

    /// Reads the latest state or finalized answer of a scoped portable turn.
    pub(crate) async fn portable_turn_payload(
        &self,
        chat: &str,
        workspace: &str,
        turn: &str,
        kind: &str,
    ) -> Result<Option<serde_json::Value>, StorageError> {
        use rusqlite::OptionalExtension;
        let database = self.database.lock().await;
        let bytes: Option<Vec<u8>> = database
            .connection()
            .query_row(
                "SELECT e.authoritative_payload FROM conversation_log_events e
                 JOIN conversation_log_metadata m ON m.conversation_id=e.conversation_id
                 WHERE e.conversation_id=?1 AND m.workspace_id=?2 AND e.turn_id=?3
                 AND e.kind=?4 ORDER BY e.sequence DESC LIMIT 1",
                [chat, workspace, turn, kind],
                |row| row.get(0),
            )
            .optional()
            .map_err(|_| StorageError::InvalidInput("portable turn lookup failed".into()))?;
        bytes
            .map(|data| serde_json::from_slice(&data).map_err(StorageError::from))
            .transpose()
    }

    /// Appends a validated lifecycle transition to the common conversation journal.
    pub(crate) async fn record_portable_turn_state(
        &self,
        chat: &str,
        workspace: &str,
        turn: &str,
        payload: &serde_json::Value,
    ) -> Result<(), StorageError> {
        let database = self.database.lock().await;
        let connection = database.connection();
        let accepted: bool = connection
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM conversation_log_events e
                 JOIN conversation_log_metadata m ON m.conversation_id=e.conversation_id
                 WHERE e.conversation_id=?1 AND m.workspace_id=?2 AND e.turn_id=?3
                 AND e.kind='user_message_accepted')",
                [chat, workspace, turn],
                |row| row.get(0),
            )
            .map_err(|_| StorageError::InvalidInput("portable turn lookup failed".into()))?;
        if !accepted {
            return Err(StorageError::InvalidInput("unknown portable turn".into()));
        }
        let bytes = serde_json::to_vec(payload)?;
        evohime_local_storage::domains::audit::append_event(
            connection,
            evohime_local_storage::domains::audit::NewConversationEvent {
                conversation_id: chat,
                workspace_id: workspace,
                kind: "portable_task_state",
                category: "task",
                authoritative_payload: &bytes,
                renderer_payload: &bytes,
                correlation_id: Some(turn),
                causation_id: None,
                task_id: Some(turn),
                run_id: None,
                turn_id: Some(turn),
                client_message_id: None,
                persistence_class: "durable",
                sensitivity: "user_content",
                timestamp_ms: task_memory::now_millis() as i64,
            },
        )?;
        Ok(())
    }

    /// Stores the current prompt of a Hive role-agent session.
    ///
    /// The turn id is intentionally separate from the delegated task id so
    /// child tool streams are not projected into the role conversation. Only
    /// the prompt and the final answer become durable model history.
    ///
    /// # Errors
    ///
    /// Returns [`StorageError`] when the message cannot be accepted.
    pub async fn accept_hive_agent_turn(
        &self,
        conversation_id: &str,
        workspace_id: &str,
        turn_id: &str,
        content: &str,
    ) -> Result<(), StorageError> {
        self.accept_hive_agent_turn_bound(conversation_id, workspace_id, turn_id, content, None)
            .await
    }

    /// Accepts the user message with the exact selected image identity.
    /// Retries without the same image binding are conflicting submissions.
    pub(crate) async fn accept_hive_agent_turn_bound(
        &self,
        conversation_id: &str,
        workspace_id: &str,
        turn_id: &str,
        content: &str,
        image: Option<&crate::user_chat_image::UserImageBinding>,
    ) -> Result<(), StorageError> {
        use sha2::{Digest, Sha256};

        let mut draft = crate::conversation_event_log::user_message_draft(content)
            .map_err(|error| StorageError::InvalidInput(error.to_string()))?;
        let content_hash = if let Some(binding) = image {
            let payload = serde_json::json!({"content": content, "image_binding": binding});
            draft.authoritative_payload = serde_json::to_vec(&payload)?;
            // Domain separation preserves existing text-only idempotency hashes.
            let mut hash = Sha256::new();
            hash.update(b"portable-user-image-v1\0");
            hash.update(&draft.authoritative_payload);
            hex::encode(hash.finalize())
        } else {
            hex::encode(Sha256::digest(content.as_bytes()))
        };
        let database = self.database.lock().await;
        evohime_local_storage::domains::audit::accept_message(
            database.connection(),
            evohime_local_storage::domains::audit::AcceptMessageInput {
                conversation_id,
                workspace_id,
                task_id: turn_id,
                client_message_id: turn_id,
                authoritative_payload: &draft.authoritative_payload,
                renderer_payload: &draft.renderer_payload,
                content_hash: &content_hash,
                timestamp_ms: task_memory::now_millis() as i64,
            },
        )?;
        Ok(())
    }

    /// Reads only the exact accepted turn's prior text messages.
    ///
    /// # Errors
    /// Returns an error for an unknown workspace/turn or failed history lookup.
    pub async fn portable_turn_history_before(
        &self,
        chat: &str,
        workspace: &str,
        turn: &str,
    ) -> Result<Vec<evohime_model_gateway::providers::ChatMessage>, StorageError> {
        let sequence: u64 = {
            let database = self.database.lock().await;
            database
                .connection()
                .query_row(
                    "SELECT e.sequence FROM conversation_log_events e
                 JOIN conversation_log_metadata m ON m.conversation_id=e.conversation_id
                 WHERE e.conversation_id=?1 AND m.workspace_id=?2 AND e.turn_id=?3
                 AND e.kind='user_message_accepted'",
                    [chat, workspace, turn],
                    |row| row.get(0),
                )
                .map_err(|_| StorageError::InvalidInput("unknown portable turn".into()))?
        };
        self.model_conversation_history_before(chat, sequence).await
    }

    /// Stores the final answer of a Hive role-agent session.
    ///
    /// The assistant message is the prefix that the next delegation of the same
    /// role can reuse through the provider prompt cache.
    ///
    /// # Errors
    ///
    /// Returns [`StorageError`] when the answer cannot be persisted.
    pub async fn append_hive_agent_result(
        &self,
        conversation_id: &str,
        workspace_id: &str,
        turn_id: &str,
        content: &str,
    ) -> Result<(), StorageError> {
        self.append_hive_agent_message(conversation_id, workspace_id, turn_id, content, true)
            .await
    }

    /// Saves a partial answer without emitting a successful task event.
    pub async fn append_hive_agent_partial(
        &self,
        conversation_id: &str,
        workspace_id: &str,
        turn_id: &str,
        content: &str,
    ) -> Result<(), StorageError> {
        self.append_hive_agent_message(conversation_id, workspace_id, turn_id, content, false)
            .await
    }

    async fn append_hive_agent_message(
        &self,
        conversation_id: &str,
        workspace_id: &str,
        turn_id: &str,
        content: &str,
        completed: bool,
    ) -> Result<(), StorageError> {
        if content.trim().is_empty() {
            return Ok(());
        }
        let payload = serde_json::to_vec(&serde_json::json!({"final_message": content}))?;
        let drafts = crate::conversation_event_log::project_core_event("task.completed", &payload)
            .map_err(|error| StorageError::InvalidInput(error.to_string()))?;
        let database = self.database.lock().await;
        for draft in drafts
            .into_iter()
            .filter(|draft| completed || draft.kind == "assistant_message_finalized")
        {
            evohime_local_storage::domains::audit::append_event(
                database.connection(),
                evohime_local_storage::domains::audit::NewConversationEvent {
                    conversation_id,
                    workspace_id,
                    kind: &draft.kind,
                    category: &draft.category,
                    authoritative_payload: &draft.authoritative_payload,
                    renderer_payload: &draft.renderer_payload,
                    correlation_id: Some(turn_id),
                    causation_id: None,
                    task_id: Some(turn_id),
                    run_id: None,
                    turn_id: Some(turn_id),
                    client_message_id: None,
                    persistence_class: &draft.persistence_class,
                    sensitivity: &draft.sensitivity,
                    timestamp_ms: task_memory::now_millis() as i64,
                },
            )?;
        }
        Ok(())
    }

    /// Reads a bounded page of conversation events newer than a sequence.
    ///
    /// The page is ordered by event sequence and uses a dedicated read-database
    /// lease so history inspection does not hold the write connection.
    ///
    /// # Errors
    ///
    /// Returns [`StorageError`] if a read lease is unavailable or the query
    /// fails.
    pub async fn conversation_history_after(
        &self,
        conversation_id: &str,
        after_sequence: u64,
        limit: usize,
    ) -> Result<evohime_local_storage::domains::audit::ConversationEventPage, StorageError> {
        let lease = self.checkout_read_database().await?;
        let database = lease
            .database()
            .ok_or_else(|| StorageError::InvalidInput("journal read lease is empty".into()))?;
        let page = evohime_local_storage::domains::audit::history_after(
            database.connection(),
            conversation_id,
            after_sequence,
            limit,
        )?;
        mark_resolved_hive_approvals(database.connection(), page)
    }

    /// Reads bounded prior user and assistant messages for a new model task.
    ///
    /// The current user message is excluded by the sequence cursor. Only
    /// durable finalized messages are returned; transient deltas and internal
    /// conversation events never enter model context.
    pub async fn model_conversation_history_before(
        &self,
        conversation_id: &str,
        before_sequence: u64,
    ) -> Result<Vec<evohime_model_gateway::providers::ChatMessage>, StorageError> {
        let lease = self.checkout_read_database().await?;
        let database = lease
            .database()
            .ok_or_else(|| StorageError::InvalidInput("journal read lease is empty".into()))?;
        let events = evohime_local_storage::domains::audit::model_history_before(
            database.connection(),
            conversation_id,
            before_sequence,
            MAX_MODEL_HISTORY_MESSAGES,
        )?;
        let mut selected = Vec::new();
        let mut total_bytes = 0usize;
        for event in events.into_iter().rev() {
            let role = match event.kind.as_str() {
                "user_message_accepted" => evohime_model_gateway::providers::ChatRole::User,
                "assistant_message_finalized" => {
                    evohime_model_gateway::providers::ChatRole::Assistant
                }
                _ => continue,
            };
            let payload: serde_json::Value =
                serde_json::from_slice(&event.authoritative_payload)
                    .map_err(|error| StorageError::InvalidInput(error.to_string()))?;
            let Some(content) = payload.get("content").and_then(serde_json::Value::as_str) else {
                return Err(StorageError::InvalidInput(
                    "conversation message content is missing".into(),
                ));
            };
            let next_bytes = total_bytes.saturating_add(content.len());
            if next_bytes > MAX_MODEL_HISTORY_BYTES {
                break;
            }
            selected.push(evohime_model_gateway::providers::ChatMessage::text(
                role, content,
            ));
            total_bytes = next_bytes;
        }
        selected.reverse();
        Ok(selected)
    }

    /// Persists model-usage projections for the conversation bound to a task.
    ///
    /// Usage without a conversation binding is ignored. Bound usage is stored
    /// in the authoritative conversation log and projected to the renderer.
    ///
    /// # Errors
    ///
    /// Returns [`StorageError`] for serialization, projection, or storage
    /// failures.
    pub async fn record_conversation_usage(
        &self,
        task_id: &str,
        payload: serde_json::Value,
    ) -> Result<(), StorageError> {
        let bytes = serde_json::to_vec(&payload)?;
        let drafts = crate::conversation_event_log::project_core_event("model.usage", &bytes)
            .map_err(|error| StorageError::InvalidInput(error.to_string()))?;
        let database = self.database.lock().await;
        let Some((conversation_id, client_message_id, workspace_id)) =
            evohime_local_storage::domains::audit::task_binding(database.connection(), task_id)?
        else {
            return Ok(());
        };
        for draft in drafts {
            let stored = evohime_local_storage::domains::audit::append_event(
                database.connection(),
                evohime_local_storage::domains::audit::NewConversationEvent {
                    conversation_id: &conversation_id,
                    workspace_id: &workspace_id,
                    kind: &draft.kind,
                    category: &draft.category,
                    authoritative_payload: &draft.authoritative_payload,
                    renderer_payload: &draft.renderer_payload,
                    correlation_id: Some(&client_message_id),
                    causation_id: None,
                    task_id: Some(task_id),
                    run_id: None,
                    turn_id: Some(task_id),
                    client_message_id: None,
                    persistence_class: &draft.persistence_class,
                    sensitivity: &draft.sensitivity,
                    timestamp_ms: task_memory::now_millis() as i64,
                },
            )?;
            let renderer = crate::conversation_event_log::renderer_event(&stored)
                .map_err(|error| StorageError::InvalidInput(error.to_string()))?;
            database.append_event(
                task_id,
                "conversation.event",
                &serde_json::to_vec(&renderer)?,
            )?;
        }
        Ok(())
    }

    /// Atomically claims dispatch of an accepted client message.
    ///
    /// Returns `true` only for the caller that transitions the message into the
    /// claimed state; retries observe the existing claim.
    ///
    /// # Errors
    ///
    /// Returns [`StorageError`] if the claim cannot be stored.
    pub async fn claim_conversation_dispatch(
        &self,
        conversation_id: &str,
        client_message_id: &str,
    ) -> Result<bool, StorageError> {
        let database = self.database.lock().await;
        Ok(
            evohime_local_storage::domains::audit::claim_message_dispatch(
                database.connection(),
                conversation_id,
                client_message_id,
            )?,
        )
    }

    /// Records whether a claimed conversation message was dispatched.
    ///
    /// `dispatched` selects the terminal dispatch outcome persisted for the
    /// message.
    ///
    /// # Errors
    ///
    /// Returns [`StorageError`] if the state transition cannot be stored.
    pub async fn finish_conversation_dispatch(
        &self,
        conversation_id: &str,
        client_message_id: &str,
        dispatched: bool,
    ) -> Result<(), StorageError> {
        let database = self.database.lock().await;
        Ok(
            evohime_local_storage::domains::audit::finish_message_dispatch(
                database.connection(),
                conversation_id,
                client_message_id,
                dispatched,
            )?,
        )
    }

    /// Reads a bounded page of conversation events older than a sequence.
    ///
    /// Events are returned in sequence order using a dedicated read-database
    /// lease.
    ///
    /// # Errors
    ///
    /// Returns [`StorageError`] if a read lease is unavailable or the query
    /// fails.
    pub async fn conversation_history_before(
        &self,
        conversation_id: &str,
        before_sequence: u64,
        limit: usize,
    ) -> Result<evohime_local_storage::domains::audit::ConversationEventPage, StorageError> {
        let lease = self.checkout_read_database().await?;
        let database = lease
            .database()
            .ok_or_else(|| StorageError::InvalidInput("journal read lease is empty".into()))?;
        let page = evohime_local_storage::domains::audit::history_before(
            database.connection(),
            conversation_id,
            // The latest-page sentinel u64::MAX must not wrap to -1 in SQLite.
            before_sequence.min(i64::MAX as u64),
            limit,
        )?;
        mark_resolved_hive_approvals(database.connection(), page)
    }

    /// Запрос `summarize now` на текущую сборку контекста задачи.
    pub async fn request_context_summarize(&self, task_id: &str) -> Result<(), StorageError> {
        let database = self.database.lock().await;
        evohime_local_storage::context_command_store::ContextCommandStore::new(
            database.connection(),
        )
        .request_summarize(task_id, task_memory::now_millis() as i64)
    }

    /// `pin/unpin item` для сборки контекста задачи.
    pub async fn set_context_pin(
        &self,
        task_id: &str,
        item_id: &str,
        pinned: bool,
    ) -> Result<(), StorageError> {
        let database = self.database.lock().await;
        evohime_local_storage::context_command_store::ContextCommandStore::new(
            database.connection(),
        )
        .set_pin(task_id, item_id, pinned, task_memory::now_millis() as i64)
    }

    /// Чтение полного содержимого артефакта: доступ ограничен задачей-владельцем
    /// и её детьми, а `content_hash` сверяется заново.
    pub async fn read_context_artifact(
        &self,
        task_id: &str,
        locator: &str,
    ) -> Result<String, StorageError> {
        let database = self.database.lock().await;
        let store =
            evohime_local_storage::domains::workflow::ArtifactStore::new(database.connection());
        let reference = store
            .get_ref(locator)?
            .ok_or_else(|| StorageError::Context(format!("artifact {locator} was not found")))?;
        let kind = evohime_context_budget::item::ItemKind::ToolResult.as_str();
        store.read(
            locator,
            task_id,
            std::slice::from_ref(&reference.owner_task_id),
            kind,
            task_memory::now_millis() as i64,
        )
    }

    /// Каскад `forget memory` (01.5): вместе с записью памяти удаляются
    /// производные scratchpad-ссылки и task artifacts. Факт удаления остаётся
    /// в аудите в redacted виде.
    pub async fn forget_context_derivatives(
        &self,
        task_id: &str,
        memory_id: &str,
    ) -> Result<(usize, usize), StorageError> {
        let now = task_memory::now_millis() as i64;
        let database = self.database.lock().await;
        let scratchpad =
            evohime_local_storage::scratchpad_store::ScratchpadStore::new(database.connection());
        let removed_notes = scratchpad.forget(memory_id)?;
        let artifacts =
            evohime_local_storage::domains::workflow::ArtifactStore::new(database.connection());
        let removed_artifacts =
            artifacts.forget_task_artifacts(task_id, now, "forget memory cascade")?;
        let commands = evohime_local_storage::context_command_store::ContextCommandStore::new(
            database.connection(),
        );
        commands.audit(
            task_id,
            "forget_memory_cascade",
            Some(memory_id),
            evohime_local_storage::context_command_store::CommandOutcome::Applied,
            now,
        )?;
        Ok((removed_notes, removed_artifacts))
    }

    /// Ротация ledger. Возвращает число удалённых записей.
    pub async fn prune_context_ledger(&self, now: i64) -> Result<u64, StorageError> {
        let database = self.database.lock().await;
        let store = evohime_local_storage::context_ledger_store::ContextLedgerStore::new(
            database.connection(),
        )?;
        store.prune(now)
    }
}
