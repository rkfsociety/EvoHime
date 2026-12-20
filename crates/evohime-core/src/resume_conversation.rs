//! Verifies the durable accepted message behind a resumed chat task.

use crate::core_protocol::ConversationTaskContext;
use serde::{Deserialize, Serialize};
use std::path::Path;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct ResumeConversation {
    pub context: ConversationTaskContext,
    pub client_message_id: String,
    pub workspace_id: String,
}

/// Verifies the exact accepted message, task binding and history cursor.
pub(crate) fn valid(
    database: &evohime_local_storage::LocalDatabase,
    binding: &ResumeConversation,
    task_id: &str,
    workspace: &Path,
    objective: &str,
) -> Result<bool, evohime_local_storage::StorageError> {
    use rusqlite::OptionalExtension;
    if binding.workspace_id != crate::task_memory::project_scope_id(&workspace.to_string_lossy()) {
        return Ok(false);
    }
    if binding.client_message_id.is_empty() || binding.context.conversation_id.is_empty() {
        return Ok(false);
    }
    let Ok(sequence) = i64::try_from(binding.context.before_sequence) else {
        return Ok(false);
    };
    let row: Option<(Vec<u8>, String)> = database.connection().query_row(
        "SELECT e.authoritative_payload, c.content_hash
         FROM conversation_log_events e
         JOIN conversation_log_client_messages c ON c.conversation_id = e.conversation_id
           AND c.event_sequence = e.sequence AND c.task_id = e.task_id
           AND c.client_message_id = e.client_message_id
         JOIN conversation_log_task_bindings b ON b.conversation_id = e.conversation_id
           AND b.client_message_id = c.client_message_id AND b.task_id = c.task_id
         JOIN conversation_log_metadata m ON m.conversation_id = e.conversation_id
         WHERE e.conversation_id = ?1 AND e.sequence = ?2 AND e.task_id = ?3
           AND e.client_message_id = ?4 AND m.workspace_id = ?5 AND e.kind = 'user_message_accepted'",
        rusqlite::params![binding.context.conversation_id, sequence, task_id,
            binding.client_message_id, binding.workspace_id],
        |row| Ok((row.get(0)?, row.get(1)?)),
    ).optional()?;
    let Some((payload, hash)) = row else {
        return Ok(false);
    };
    let Ok(payload) = serde_json::from_slice::<serde_json::Value>(&payload) else {
        return Ok(false);
    };
    let Some(content) = payload.get("content").and_then(serde_json::Value::as_str) else {
        return Ok(false);
    };
    Ok(crate::sha256_hex(content.as_bytes()) == hash && content.trim() == objective.trim())
}

pub(crate) fn capture(
    database: &evohime_local_storage::LocalDatabase,
    context: &ConversationTaskContext,
    task_id: &str,
    workspace: &Path,
    objective: &str,
) -> Result<Option<ResumeConversation>, evohime_local_storage::StorageError> {
    use rusqlite::OptionalExtension;
    let row: Option<(String, String, String)> = database
        .connection()
        .query_row(
            "SELECT b.conversation_id, b.client_message_id, m.workspace_id
         FROM conversation_log_task_bindings b
         JOIN conversation_log_metadata m ON m.conversation_id = b.conversation_id
         WHERE b.task_id = ?1",
            [task_id],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .optional()?;
    let Some((conversation_id, client_message_id, workspace_id)) = row else {
        return Ok(None);
    };
    if conversation_id != context.conversation_id {
        return Ok(None);
    }
    let binding = ResumeConversation {
        context: context.clone(),
        client_message_id,
        workspace_id,
    };
    Ok(valid(database, &binding, task_id, workspace, objective)?.then_some(binding))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn accepted_turn_is_bound_to_task_workspace_cursor_and_content() {
        let root = std::env::temp_dir().join(format!(
            "evohime-conversation-resume-{}",
            uuid::Uuid::new_v4()
        ));
        std::fs::create_dir_all(&root).expect("workspace");
        let journal = crate::EventJournal::open(root.join("journal.db")).expect("journal");
        let task = uuid::Uuid::new_v4().to_string();
        let scope = crate::task_memory::project_scope_id(&root.to_string_lossy());
        let (accepted, _) = journal
            .accept_conversation_message(
                "chat-1",
                &scope,
                &task,
                "message-1",
                "Inspect the project",
            )
            .await
            .expect("accept message");
        let context = ConversationTaskContext {
            conversation_id: "chat-1".into(),
            before_sequence: accepted.event.sequence,
        };
        {
            let database = journal.database().lock().await;
            let binding = capture(&database, &context, &task, &root, "Inspect the project")
                .expect("capture")
                .expect("accepted binding");
            assert!(
                valid(&database, &binding, &task, &root, "Inspect the project").expect("validate")
            );
            assert!(!valid(&database, &binding, &task, &root, "different").expect("validate"));
            assert!(!valid(
                &database,
                &binding,
                "other-task",
                &root,
                "Inspect the project"
            )
            .expect("validate"));
            let mut wrong_cursor = binding.clone();
            wrong_cursor.context.before_sequence =
                wrong_cursor.context.before_sequence.saturating_add(1);
            assert!(!valid(
                &database,
                &wrong_cursor,
                &task,
                &root,
                "Inspect the project"
            )
            .expect("validate"));
            let mut wrong_chat = binding;
            wrong_chat.context.conversation_id = "chat-2".into();
            assert!(
                !valid(&database, &wrong_chat, &task, &root, "Inspect the project")
                    .expect("validate")
            );
        }
        drop(journal);
        let _ = std::fs::remove_dir_all(root);
    }
}
