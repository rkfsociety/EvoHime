//! Durable admission fence for signed ordinary-chat lifecycle effects.
//! No authority to erase journal contents; removal from the sidebar keeps an exact tombstone.
//! A caller must separately authenticate the current exact grant, prove the
//! installed Shell's disposable marker and renderer readiness, and check the
//! live coordinator. The durable fence is not by itself an effect grant.

use evohime_local_storage::{LocalDatabase, StorageError};
use rusqlite::{params, Connection, OptionalExtension, Transaction, TransactionBehavior};

fn uuid(value: &str) -> bool {
    uuid::Uuid::parse_str(value).is_ok_and(|id| {
        id.get_version_num() == 4
            && id.get_variant() == uuid::Variant::RFC4122
            && id.to_string() == value
    })
}

fn digest(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

fn table_exists(db: &Connection, table: &str) -> rusqlite::Result<bool> {
    db.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name=?1)",
        [table],
        |row| row.get(0),
    )
}

/// Restrict future user turns and recovery only for the exact reserved chat
/// or task. Missing schema is the old inactive feature, not an authority.
/// A held or unknown fence does not expire on wall-clock time.
pub(crate) fn admission_fenced(
    db: &Connection,
    conversation: Option<&str>,
    task: &str,
) -> rusqlite::Result<bool> {
    let conversation = conversation.filter(|value| {
        value.starts_with("local-assistant-chat-")
            || crate::ordinary_chat_turn_queue::ordinary_chat_id(value)
    });
    let task = task.starts_with("local-assistant-task-").then_some(task);
    if conversation.is_none() && task.is_none() {
        return Ok(false);
    }
    if table_exists(db, "local_assistant_chat_lifecycle_deleted")?
        && db.query_row(
            "SELECT EXISTS(SELECT 1 FROM local_assistant_chat_lifecycle_deleted
              WHERE chat_id=?1 OR task_id=?2)",
            params![conversation, task],
            |row| row.get::<_, bool>(0),
        )?
    {
        return Ok(true);
    }
    if !table_exists(db, "local_assistant_chat_lifecycle_fences")? {
        return Ok(false);
    }
    db.query_row(
        "SELECT EXISTS(SELECT 1 FROM local_assistant_chat_lifecycle_fences
          WHERE chat_id=?1 OR task_id=?2)",
        params![conversation, task],
        |row| row.get(0),
    )
}

/// Identity metadata only. Never return prompts, history, paths or secrets.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct DisposableSeed {
    pub connection_id: String,
    pub grant_revision: u64,
    pub project_id: String,
    pub project_version: i64,
    pub identity_digest: String,
    pub chat_id: String,
    pub task_id: String,
    pub message_id: String,
    pub goal_digest: String,
}

/// A conservative Core-side eligibility check; caller holds the authoritative
/// journal lock. This does not prove a live Shell marker or a current grant.
#[allow(dead_code)]
pub(crate) fn sole_terminal_seed(
    db: &LocalDatabase,
    connection_id: &str,
    grant_revision: u64,
    project_id: &str,
    chat_id: &str,
) -> Result<Option<DisposableSeed>, StorageError> {
    let Some(seed) = chat_id
        .strip_prefix("local-assistant-chat-")
        .filter(|id| uuid(id))
    else {
        return Ok(None);
    };
    if !connection_id
        .strip_prefix("local-assistant-")
        .is_some_and(uuid)
        || !project_id
            .strip_prefix("shell-project-")
            .is_some_and(digest)
        || grant_revision == 0
        || !table_exists(db.connection(), "local_assistant_chat_requests")?
    {
        return Ok(None);
    }
    let task_id = format!("local-assistant-task-{seed}");
    let message_id = format!("local-assistant-message-{seed}");
    let conn = db.connection();
    // Selected seeds carry a different owner-reservation contract. Until the
    // lifecycle protocol binds that exact intent, do not treat them as legacy
    // disposable chats.
    if crate::local_assistant_selected_seed::selected_origin(conn, chat_id)? {
        return Ok(None);
    }
    let count: i64 = conn.query_row(
        "SELECT count(*) FROM local_assistant_chat_requests WHERE chat_id=?1",
        [chat_id],
        |row| row.get(0),
    )?;
    if count != 1 {
        return Ok(None);
    }
    let row: Option<(i64, String, String)> = conn
        .query_row(
            "SELECT project_version,identity_digest,goal_digest FROM local_assistant_chat_requests
          WHERE connection_id=?1 AND grant_revision=?2 AND project_id=?3 AND chat_id=?4
          AND task_id=?5 AND message_id=?6 AND state='admitted'",
            params![
                connection_id,
                grant_revision,
                project_id,
                chat_id,
                task_id,
                message_id
            ],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .optional()?;
    let Some((project_version, identity_digest, goal_digest)) = row else {
        return Ok(None);
    };
    if project_version <= 0 || !digest(&identity_digest) || !digest(&goal_digest) {
        return Ok(None);
    }
    let Some(project) = db.get_project(project_id)? else {
        return Ok(None);
    };
    let Ok(identity) = crate::typed_agent_handoff_contract::resolve_project_identity(&project)
    else {
        return Ok(None);
    };
    if identity.project_id != project_id
        || identity.project_version != project_version
        || identity.identity_digest != identity_digest
    {
        return Ok(None);
    }
    let workspace = crate::task_memory::project_scope_id(&project.workspace_path);
    if !evohime_local_storage::domains::audit::is_bound_message_dispatched(
        conn,
        &task_id,
        chat_id,
        &message_id,
        &workspace,
    )? {
        return Ok(None);
    }
    // Reject later owner use, compacted history, another task/turn, and any
    // unresolved durable effect. The latest terminal record must be complete.
    let clean: bool = conn.query_row(
        "SELECT (SELECT count(*) FROM conversation_log_client_messages WHERE conversation_id=?1)=1
         AND EXISTS(SELECT 1 FROM conversation_log_client_messages WHERE conversation_id=?1 AND task_id=?2
           AND client_message_id=?3 AND content_hash=?4 AND dispatch_state='dispatched')
         AND (SELECT count(*) FROM conversation_log_task_bindings WHERE conversation_id=?1)=1
         AND NOT EXISTS(SELECT 1 FROM conversation_log_compacted_ranges WHERE conversation_id=?1)
         AND EXISTS(SELECT 1 FROM conversation_log_metadata WHERE conversation_id=?1 AND oldest_available_sequence=1)
         AND NOT EXISTS(SELECT 1 FROM conversation_log_events WHERE conversation_id=?1 AND task_id IS NOT NULL AND task_id<>?2)",
        params![chat_id,task_id,message_id,goal_digest], |row|row.get(0),
    )?;
    // The durable FIFO is additive. If its table exists, no queued, claimed,
    // uncertain, or dispatched-but-unsettled turn may be hidden by this
    // lifecycle mutation, even when the visible previous turn is terminal.
    let queued = table_exists(conn, "ordinary_chat_turn_queue")?
        && conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM ordinary_chat_turn_queue WHERE conversation_id=?1
              AND state NOT IN ('settled','rejected'))",
            [chat_id],
            |row| row.get::<_, bool>(0),
        )?;
    if !clean
        || queued
        || db.task_has_unresolved_effect(&task_id, "")?
        || evohime_local_storage::workflow_store::has_active_run_for_task(conn, &task_id)
            .unwrap_or(true)
    {
        return Ok(None);
    }
    // Workflow activity is checked by the future owner authorization as well
    // as live coordinator task state before any authorization leaves Core.
    let terminal: Option<(String, Vec<u8>)> = conn.query_row(
        "SELECT kind,renderer_payload FROM conversation_log_events WHERE conversation_id=?1 AND task_id=?2
         AND kind IN ('task_started','task_completed','task_failed','task_stopped') ORDER BY sequence DESC LIMIT 1",
        params![chat_id,task_id], |row| Ok((row.get(0)?,row.get(1)?)),
    ).optional()?;
    let terminal = terminal.is_some_and(|(kind, payload)| match kind.as_str() {
        "task_failed" | "task_stopped" => true,
        "task_completed" => serde_json::from_slice::<serde_json::Value>(&payload)
            .ok()
            .is_some_and(|value| {
                value.is_object()
                    && match value.get("terminal_status") {
                        None | Some(serde_json::Value::Null) => true,
                        Some(status) => status.as_str() == Some("success"),
                    }
            }),
        _ => false,
    });
    if !terminal {
        return Ok(None);
    }
    Ok(Some(DisposableSeed {
        connection_id: connection_id.into(),
        grant_revision,
        project_id: project_id.into(),
        project_version,
        identity_digest,
        chat_id: chat_id.into(),
        task_id,
        message_id,
        goal_digest,
    }))
}

/// Bind an already registered ordinary chat to the same exact lifecycle
/// fence when its tasks are all durably terminal. This path does not create
/// or admit a task; the owner Shell still verifies the exact chat record.
pub(crate) fn existing_ordinary_chat_seed(
    db: &LocalDatabase,
    connection_id: &str,
    grant_revision: u64,
    project_id: &str,
    chat_id: &str,
) -> Result<Option<DisposableSeed>, StorageError> {
    if let Some(seed) = sole_terminal_seed(db, connection_id, grant_revision, project_id, chat_id)?
    {
        return Ok(Some(seed));
    }
    let chat_suffix = chat_id
        .strip_prefix("local-assistant-chat-")
        .filter(|id| uuid(id))
        .or_else(|| uuid(chat_id).then_some(chat_id));
    let Some(chat_suffix) = chat_suffix else {
        return Ok(None);
    };
    if !connection_id
        .strip_prefix("local-assistant-")
        .is_some_and(uuid)
        || !project_id
            .strip_prefix("shell-project-")
            .is_some_and(digest)
        || grant_revision == 0
    {
        return Ok(None);
    }
    let Some(project) = db.get_project(project_id)? else {
        return Ok(None);
    };
    if !crate::ipc_bridge::ipc_bridge_ambient_workflow::local_assistant_project_admitted(
        db.connection(),
        project_id,
    )
    .map_err(|error| StorageError::InvalidInput(error.into()))?
    {
        return Ok(None);
    }
    let identity = crate::typed_agent_handoff_contract::resolve_project_identity(&project)
        .map_err(|_| StorageError::InvalidInput("project identity unavailable".into()))?;
    if identity.project_id != project_id
        || project_id
            != format!(
                "shell-project-{}",
                crate::task_memory::project_scope_id(&project.workspace_path)
            )
    {
        return Ok(None);
    }
    let conn = db.connection();
    if !table_exists(conn, "conversation_log_metadata")?
        || !table_exists(conn, "conversation_log_events")?
    {
        return Ok(None);
    }
    if crate::local_assistant_selected_seed::selected_origin(conn, chat_id)? {
        return Ok(None);
    }
    let workspace_id = crate::task_memory::project_scope_id(&project.workspace_path);
    let exists: bool = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM conversation_log_metadata WHERE conversation_id=?1 AND workspace_id=?2)",
        params![chat_id, workspace_id],
        |row| row.get(0),
    )?;
    if !exists || crate::ordinary_chat_turn_queue::has_unsettled(conn, chat_id)? {
        return Ok(None);
    }
    let mut statement = conn.prepare(
        "SELECT task_id FROM conversation_log_events WHERE conversation_id=?1 AND task_id IS NOT NULL GROUP BY task_id ORDER BY MIN(sequence)",
    )?;
    let tasks = statement
        .query_map([chat_id], |row| row.get::<_, String>(0))?
        .collect::<Result<Vec<_>, _>>()?;
    if tasks.len() > 160 {
        return Ok(None);
    }
    for task_id in &tasks {
        if db.task_has_unresolved_effect(task_id, "")?
            || evohime_local_storage::workflow_store::has_active_run_for_task(conn, task_id)
                .unwrap_or(true)
        {
            return Ok(None);
        }
        let terminal: Option<(String, Vec<u8>)> = conn
            .query_row(
                "SELECT kind,renderer_payload FROM conversation_log_events WHERE conversation_id=?1 AND task_id=?2
                 AND kind IN ('task_started','task_completed','task_failed','task_stopped') ORDER BY sequence DESC LIMIT 1",
                params![chat_id, task_id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;
        let terminal = terminal.is_some_and(|(kind, payload)| match kind.as_str() {
            "task_failed" | "task_stopped" => true,
            "task_completed" => serde_json::from_slice::<serde_json::Value>(&payload)
                .ok()
                .is_some_and(|value| {
                    value.is_object()
                        && match value.get("terminal_status") {
                            None | Some(serde_json::Value::Null) => true,
                            Some(status) => status.as_str() == Some("success"),
                        }
                }),
            _ => false,
        });
        if !terminal {
            return Ok(None);
        }
    }
    let goal_digest = crate::sha256_hex(
        format!(
            "existing-ordinary-chat-v1|{project_id}|{chat_id}|{}",
            identity.identity_digest
        )
        .as_bytes(),
    );
    Ok(Some(DisposableSeed {
        connection_id: connection_id.to_owned(),
        grant_revision,
        project_id: project_id.to_owned(),
        project_version: identity.project_version,
        identity_digest: identity.identity_digest,
        chat_id: chat_id.to_owned(),
        task_id: format!("local-assistant-task-{chat_suffix}"),
        message_id: format!("local-assistant-message-{chat_suffix}"),
        goal_digest,
    }))
}

pub(crate) fn schema(db: &Connection) -> rusqlite::Result<()> {
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS local_assistant_chat_lifecycle_fences (
        chat_id TEXT PRIMARY KEY NOT NULL, task_id TEXT NOT NULL UNIQUE,
        fence_id TEXT NOT NULL UNIQUE, connection_id TEXT NOT NULL,
        operation_id TEXT NOT NULL, grant_revision INTEGER NOT NULL,
        project_id TEXT NOT NULL, identity_digest TEXT NOT NULL, project_version INTEGER NOT NULL,
        owner_generation TEXT NOT NULL, state TEXT NOT NULL CHECK(state IN ('held','unknown')),
        acquired_at_ms INTEGER NOT NULL);
        CREATE TABLE IF NOT EXISTS local_assistant_chat_lifecycle_deleted (
          chat_id TEXT PRIMARY KEY NOT NULL, task_id TEXT NOT NULL UNIQUE,
          fence_id TEXT NOT NULL UNIQUE, connection_id TEXT NOT NULL,
          operation_id TEXT NOT NULL, grant_revision INTEGER NOT NULL,
          project_id TEXT NOT NULL, identity_digest TEXT NOT NULL, project_version INTEGER NOT NULL,
          acquired_at_ms INTEGER NOT NULL);",
    )
}

/// Closed durable reservation. Caller must hold the journal lock, authenticate
/// current grant and exact Main readiness, and obtain an independent live
/// coordinator/quiescence check *after* acquisition before delivering effect.
/// The exact seed is revalidated within the immediate authority transaction.
#[allow(dead_code)]
pub(crate) fn acquire_fence(
    db: &LocalDatabase,
    seed: &DisposableSeed,
    operation_id: &str,
    fence_id: &str,
    owner_generation: &str,
    now_ms: i64,
) -> Result<bool, StorageError> {
    schema(db.connection())?;
    let tx = Transaction::new_unchecked(db.connection(), TransactionBehavior::Immediate)?;
    let acquired = acquire_fence_in_transaction(
        db,
        &tx,
        seed,
        operation_id,
        fence_id,
        owner_generation,
        now_ms,
    )?;
    tx.commit()?;
    Ok(acquired)
}

/// The operation receipt and exact admission fence are installed in the same
/// immediate transaction. The caller has already checked current grant and
/// exact owner lease while holding the journal mutex.
#[allow(clippy::too_many_arguments)]
pub(crate) fn acquire_fence_in_transaction(
    db: &LocalDatabase,
    tx: &Transaction<'_>,
    seed: &DisposableSeed,
    operation_id: &str,
    fence_id: &str,
    owner_generation: &str,
    now_ms: i64,
) -> Result<bool, StorageError> {
    if !uuid(operation_id)
        || !uuid(fence_id)
        || owner_generation.is_empty()
        || owner_generation.len() > 256
        || now_ms < 0
    {
        return Ok(false);
    }
    if existing_ordinary_chat_seed(
        db,
        &seed.connection_id,
        seed.grant_revision,
        &seed.project_id,
        &seed.chat_id,
    )?
    .as_ref()
        != Some(seed)
        || admission_fenced(tx, Some(&seed.chat_id), &seed.task_id)?
    {
        return Ok(false);
    }
    Ok(tx.execute("INSERT INTO local_assistant_chat_lifecycle_fences
        (chat_id,task_id,fence_id,connection_id,operation_id,grant_revision,project_id,identity_digest,project_version,owner_generation,state,acquired_at_ms)
        VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,'held',?11)",
        params![seed.chat_id,seed.task_id,fence_id,seed.connection_id,operation_id,seed.grant_revision,seed.project_id,seed.identity_digest,seed.project_version,owner_generation,now_ms])?==1)
}

/// Losing the owner response does not release the admission barrier.
#[allow(dead_code)]
pub(crate) fn mark_unknown(
    db: &Connection,
    chat_id: &str,
    fence_id: &str,
    owner_generation: &str,
) -> rusqlite::Result<bool> {
    Ok(db.execute(
        "UPDATE local_assistant_chat_lifecycle_fences SET state='unknown'
        WHERE chat_id=?1 AND fence_id=?2 AND owner_generation=?3 AND state='held'",
        params![chat_id, fence_id, owner_generation],
    )? == 1)
}

/// Only an independently authenticated exact owner completion can release
/// its own held reservation. Future reconciliation must use a separate
/// owner proof that the single-instance Shell has drained mutation queues;
/// no timer, retry, grant expiry or process reconnect may call this blindly.
#[allow(dead_code)]
pub(crate) fn release_after_verified_completion(
    db: &Connection,
    chat_id: &str,
    fence_id: &str,
    owner_generation: &str,
) -> rusqlite::Result<bool> {
    Ok(db.execute(
        "DELETE FROM local_assistant_chat_lifecycle_fences
        WHERE chat_id=?1 AND fence_id=?2 AND owner_generation=?3 AND state IN ('held','unknown')",
        params![chat_id, fence_id, owner_generation],
    )? == 1)
}

/// Closed reconciliation storage boundary. The future caller must obtain a
/// fresh authenticated owner-Shell witness that the single-instance Main has
/// drained the ChatStore mutation queue and will not emit a late write for
/// this exact fence. This cannot be called by the remote assistant. It only
/// releases a held unknown fence; the original operation receipt stays
/// unknown and cannot be replayed or shown as applied.
#[allow(dead_code)]
pub(crate) fn release_after_verified_owner_reconciliation(
    db: &Connection,
    chat_id: &str,
    fence_id: &str,
    operation_id: &str,
    observed_owner_generation: &str,
) -> rusqlite::Result<bool> {
    if observed_owner_generation.is_empty()
        || observed_owner_generation.len() > 256
        || !uuid(operation_id)
        || !uuid(fence_id)
    {
        return Ok(false);
    }
    Ok(db.execute(
        "DELETE FROM local_assistant_chat_lifecycle_fences
        WHERE chat_id=?1 AND fence_id=?2 AND operation_id=?3 AND state='unknown'",
        params![chat_id, fence_id, operation_id],
    )? == 1)
}

/// Convert the exact verified removal fence to a durable non-content tombstone.
/// The caller holds the authoritative operation transaction. This bars future
/// admission for just this identity; it never deletes a task or journal event.
pub(crate) fn retain_deleted_tombstone(
    db: &Connection,
    chat_id: &str,
    fence_id: &str,
    owner_generation: Option<&str>,
    operation_id: Option<&str>,
) -> rusqlite::Result<bool> {
    if owner_generation.is_some() == operation_id.is_some()
        || owner_generation.is_some_and(|owner| owner.is_empty() || owner.len() > 256)
        || operation_id.is_some_and(|operation| !uuid(operation))
    {
        return Ok(false);
    }
    let inserted = db.execute(
        "INSERT INTO local_assistant_chat_lifecycle_deleted
        (chat_id,task_id,fence_id,connection_id,operation_id,grant_revision,project_id,identity_digest,project_version,acquired_at_ms)
        SELECT chat_id,task_id,fence_id,connection_id,operation_id,grant_revision,project_id,identity_digest,project_version,acquired_at_ms
        FROM local_assistant_chat_lifecycle_fences WHERE chat_id=?1 AND fence_id=?2
        AND ((?3 IS NOT NULL AND owner_generation=?3 AND state IN ('held','unknown'))
          OR (?4 IS NOT NULL AND operation_id=?4 AND state='unknown'))",
        params![chat_id, fence_id, owner_generation, operation_id],
    )?;
    if inserted != 1 {
        return Ok(false);
    }
    Ok(db.execute(
        "DELETE FROM local_assistant_chat_lifecycle_fences WHERE chat_id=?1 AND fence_id=?2",
        params![chat_id, fence_id],
    )? == 1)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn preexisting_chat_can_be_bound_only_when_its_core_tasks_are_terminal() {
        use evohime_local_storage::domains::audit;
        let temp = tempfile::tempdir().unwrap();
        let folder = temp.path().join("project");
        std::fs::create_dir(&folder).unwrap();
        let folder = folder.to_str().unwrap();
        let journal = crate::EventJournal::open(temp.path().join("journal.db")).unwrap();
        let db = journal.database().lock().await;
        let project_id = format!(
            "shell-project-{}",
            crate::task_memory::project_scope_id(folder)
        );
        crate::typed_agent_handoff_contract::register_shell_project(
            &db,
            &project_id,
            0,
            serde_json::from_value(serde_json::json!({"title":"Test","workspace_path":folder}))
                .unwrap(),
        )
        .unwrap();
        let connection = format!("local-assistant-{}", uuid::Uuid::new_v4());
        let suffix = uuid::Uuid::new_v4().to_string();
        let chat = suffix.clone();
        let task = format!("local-assistant-task-{suffix}");
        let scope = crate::task_memory::project_scope_id(folder);
        let payload = b"{}";
        audit::append_event(
            db.connection(),
            audit::NewConversationEvent {
                conversation_id: &chat,
                workspace_id: &scope,
                kind: "chat_created",
                category: "chat",
                authoritative_payload: payload,
                renderer_payload: payload,
                correlation_id: None,
                causation_id: None,
                task_id: None,
                run_id: None,
                turn_id: None,
                client_message_id: None,
                persistence_class: "durable",
                sensitivity: "internal",
                timestamp_ms: 1,
            },
        )
        .unwrap();
        let seed = existing_ordinary_chat_seed(&db, &connection, 2, &project_id, &chat)
            .unwrap()
            .unwrap();
        assert!(sole_terminal_seed(&db, &connection, 2, &project_id, &chat)
            .unwrap()
            .is_none());
        assert_eq!(seed.task_id, format!("local-assistant-task-{suffix}"));
        assert!(acquire_fence(
            &db,
            &seed,
            &uuid::Uuid::new_v4().to_string(),
            &uuid::Uuid::new_v4().to_string(),
            "owner",
            2
        )
        .unwrap());
        assert!(admission_fenced(db.connection(), Some(&chat), &seed.task_id).unwrap());
        audit::append_event(
            db.connection(),
            audit::NewConversationEvent {
                conversation_id: &chat,
                workspace_id: &scope,
                kind: "task_started",
                category: "task",
                authoritative_payload: payload,
                renderer_payload: payload,
                correlation_id: Some(&task),
                causation_id: None,
                task_id: Some(&task),
                run_id: None,
                turn_id: None,
                client_message_id: None,
                persistence_class: "durable",
                sensitivity: "internal",
                timestamp_ms: 3,
            },
        )
        .unwrap();
        assert!(
            existing_ordinary_chat_seed(&db, &connection, 2, &project_id, &chat)
                .unwrap()
                .is_none()
        );
    }

    #[tokio::test]
    async fn sole_bound_terminal_seed_excludes_owner_turns_and_ambiguous_tasks() {
        use evohime_local_storage::domains::audit;
        let temp = tempfile::tempdir().unwrap();
        let folder = temp.path().join("project");
        std::fs::create_dir(&folder).unwrap();
        let folder = folder.to_str().unwrap();
        let journal = crate::EventJournal::open(temp.path().join("journal.db")).unwrap();
        let db = journal.database().lock().await;
        let conn = db.connection();
        let project_id = format!(
            "shell-project-{}",
            crate::task_memory::project_scope_id(folder)
        );
        crate::typed_agent_handoff_contract::register_shell_project(
            &db,
            &project_id,
            0,
            serde_json::from_value(serde_json::json!({"title":"Test","workspace_path":folder}))
                .unwrap(),
        )
        .unwrap();
        let identity = crate::typed_agent_handoff_contract::resolve_project_identity(
            &db.get_project(&project_id).unwrap().unwrap(),
        )
        .unwrap();
        let connection = format!("local-assistant-{}", uuid::Uuid::new_v4());
        let seed = uuid::Uuid::new_v4();
        let chat = format!("local-assistant-chat-{seed}");
        let task = format!("local-assistant-task-{seed}");
        let message = format!("local-assistant-message-{seed}");
        let hash = "a".repeat(64);
        conn.execute_batch("CREATE TABLE IF NOT EXISTS local_assistant_chat_requests (
          connection_id TEXT NOT NULL, operation_id TEXT NOT NULL, grant_revision INTEGER NOT NULL,
          project_id TEXT NOT NULL, project_version INTEGER NOT NULL, identity_digest TEXT NOT NULL,
          goal_digest TEXT NOT NULL, goal TEXT NOT NULL, chat_id TEXT NOT NULL UNIQUE,
          task_id TEXT NOT NULL UNIQUE, message_id TEXT NOT NULL UNIQUE, state TEXT NOT NULL,
          error_code TEXT, created_at INTEGER NOT NULL, expires_at INTEGER NOT NULL,
          lease TEXT, owner_session TEXT, lease_expires INTEGER, PRIMARY KEY(connection_id,operation_id))").unwrap();
        conn.execute("INSERT INTO local_assistant_chat_requests (connection_id,operation_id,grant_revision,
            project_id,project_version,identity_digest,goal_digest,goal,chat_id,task_id,message_id,state,created_at,expires_at)
            VALUES(?1,?2,2,?3,?4,?5,?6,'',?7,?8,?9,'admitted',1,100)",
            params![connection,uuid::Uuid::new_v4().to_string(),project_id,identity.project_version,identity.identity_digest,hash,chat,task,message]).unwrap();
        let scope = crate::task_memory::project_scope_id(folder);
        let body = br#"{"content":"test only"}"#;
        audit::accept_message(
            conn,
            audit::AcceptMessageInput {
                conversation_id: &chat,
                workspace_id: &scope,
                task_id: &task,
                client_message_id: &message,
                authoritative_payload: body,
                renderer_payload: body,
                content_hash: &hash,
                timestamp_ms: 1,
            },
        )
        .unwrap();
        assert!(audit::claim_message_dispatch(conn, &chat, &message).unwrap());
        audit::finish_message_dispatch(conn, &chat, &message, true).unwrap();
        assert!(sole_terminal_seed(&db, &connection, 2, &project_id, &chat)
            .unwrap()
            .is_none());
        let event = |kind: &str, payload: &[u8], time| {
            audit::append_event(
                conn,
                audit::NewConversationEvent {
                    conversation_id: &chat,
                    workspace_id: &scope,
                    kind,
                    category: "task",
                    authoritative_payload: payload,
                    renderer_payload: payload,
                    correlation_id: Some(&task),
                    causation_id: None,
                    task_id: Some(&task),
                    run_id: None,
                    turn_id: None,
                    client_message_id: None,
                    persistence_class: "durable",
                    sensitivity: "internal",
                    timestamp_ms: time,
                },
            )
            .unwrap();
        };
        event("task_started", b"{}", 2);
        event(
            "task_completed",
            br#"{"terminal_status":"waiting_for_ci"}"#,
            3,
        );
        assert!(sole_terminal_seed(&db, &connection, 2, &project_id, &chat)
            .unwrap()
            .is_none());
        event("task_completed", b"{}", 4);
        let exact = sole_terminal_seed(&db, &connection, 2, &project_id, &chat)
            .unwrap()
            .unwrap();
        assert!(sole_terminal_seed(&db, &connection, 3, &project_id, &chat)
            .unwrap()
            .is_none());
        conn.execute_batch("CREATE TABLE ordinary_chat_turn_queue (conversation_id TEXT NOT NULL,state TEXT NOT NULL)").unwrap();
        for state in ["queued", "claimed", "dispatch_unknown", "dispatched"] {
            conn.execute(
                "INSERT INTO ordinary_chat_turn_queue VALUES (?1,?2)",
                params![chat, state],
            )
            .unwrap();
            assert!(sole_terminal_seed(&db, &connection, 2, &project_id, &chat)
                .unwrap()
                .is_none());
            conn.execute(
                "DELETE FROM ordinary_chat_turn_queue WHERE conversation_id=?1",
                [&chat],
            )
            .unwrap();
        }
        conn.execute(
            "INSERT INTO ordinary_chat_turn_queue VALUES (?1,'settled')",
            [&chat],
        )
        .unwrap();
        assert_eq!(
            sole_terminal_seed(&db, &connection, 2, &project_id, &chat)
                .unwrap()
                .as_ref(),
            Some(&exact)
        );
        let fence = uuid::Uuid::new_v4().to_string();
        let operation = uuid::Uuid::new_v4().to_string();
        assert!(acquire_fence(&db, &exact, &operation, &fence, "owner", 5).unwrap());
        assert!(!acquire_fence(&db, &exact, &operation, &fence, "owner", 5).unwrap());
        assert!(!release_after_verified_owner_reconciliation(
            conn,
            &chat,
            &fence,
            &operation,
            "new-owner"
        )
        .unwrap());
        assert!(mark_unknown(conn, &chat, &fence, "owner").unwrap());
        assert!(admission_fenced(conn, Some(&chat), &task).unwrap());
        assert!(!release_after_verified_owner_reconciliation(
            conn,
            &chat,
            &fence,
            &uuid::Uuid::new_v4().to_string(),
            "new-owner"
        )
        .unwrap());
        assert!(release_after_verified_owner_reconciliation(
            conn,
            &chat,
            &fence,
            &operation,
            "new-owner"
        )
        .unwrap());
        audit::accept_message(
            conn,
            audit::AcceptMessageInput {
                conversation_id: &chat,
                workspace_id: &scope,
                task_id: "later-owner-task",
                client_message_id: "later-owner-message",
                authoritative_payload: body,
                renderer_payload: body,
                content_hash: &hash,
                timestamp_ms: 6,
            },
        )
        .unwrap();
        assert!(sole_terminal_seed(&db, &connection, 2, &project_id, &chat)
            .unwrap()
            .is_none());
    }

    #[test]
    fn verified_list_removal_keeps_permanent_exact_admission_tombstone() {
        let db = Connection::open_in_memory().unwrap();
        schema(&db).unwrap();
        db.execute("INSERT INTO local_assistant_chat_lifecycle_fences VALUES
            ('local-assistant-chat-a','local-assistant-task-a','fence','connection','operation',1,'project','digest',1,'owner','held',1)",[]).unwrap();
        let ordinary_chat = uuid::Uuid::new_v4().to_string();
        let unrelated_ordinary_chat = uuid::Uuid::new_v4().to_string();
        db.execute(
            "INSERT INTO local_assistant_chat_lifecycle_fences VALUES
            (?1,'local-assistant-task-ordinary','ordinary-fence','connection','operation-ordinary',1,'project','digest',1,'owner','held',1)",
            [&ordinary_chat],
        )
        .unwrap();
        assert!(!retain_deleted_tombstone(
            &db,
            "local-assistant-chat-a",
            "wrong",
            Some("owner"),
            None
        )
        .unwrap());
        assert!(!retain_deleted_tombstone(
            &db,
            "local-assistant-chat-a",
            "fence",
            Some("other"),
            None
        )
        .unwrap());
        let tx = Transaction::new_unchecked(&db, TransactionBehavior::Immediate).unwrap();
        assert!(retain_deleted_tombstone(
            &tx,
            "local-assistant-chat-a",
            "fence",
            Some("owner"),
            None
        )
        .unwrap());
        assert!(retain_deleted_tombstone(
            &tx,
            &ordinary_chat,
            "ordinary-fence",
            Some("owner"),
            None
        )
        .unwrap());
        tx.commit().unwrap();
        assert!(admission_fenced(&db, Some("local-assistant-chat-a"), "later-task").unwrap());
        assert!(admission_fenced(&db, None, "local-assistant-task-a").unwrap());
        assert!(admission_fenced(&db, Some(&ordinary_chat), "later-task").unwrap());
        assert!(!admission_fenced(
            &db,
            Some(&unrelated_ordinary_chat),
            "later-task"
        )
        .unwrap());
        assert!(!admission_fenced(
            &db,
            Some("local-assistant-chat-b"),
            "local-assistant-task-b"
        )
        .unwrap());
        assert!(!release_after_verified_completion(
            &db,
            "local-assistant-chat-a",
            "fence",
            "owner"
        )
        .unwrap());
        assert!(!retain_deleted_tombstone(
            &db,
            "local-assistant-chat-a",
            "fence",
            Some("owner"),
            None
        )
        .unwrap());
    }

    #[test]
    fn closed_schema_absence_is_inactive_and_unrelated_chats_are_not_fenced() {
        let db = Connection::open_in_memory().unwrap();
        assert!(!admission_fenced(
            &db,
            Some("local-assistant-chat-a"),
            "local-assistant-task-a"
        )
        .unwrap());
        schema(&db).unwrap();
        db.execute("INSERT INTO local_assistant_chat_lifecycle_fences VALUES
            ('local-assistant-chat-a','local-assistant-task-a','fence','connection','operation',1,'project','digest',1,'owner','held',1)",[]).unwrap();
        assert!(admission_fenced(&db, Some("local-assistant-chat-a"), "later-task").unwrap());
        assert!(admission_fenced(&db, None, "local-assistant-task-a").unwrap());
        assert!(!admission_fenced(&db, Some("ordinary-chat"), "ordinary-task").unwrap());
        assert!(!admission_fenced(
            &db,
            Some("local-assistant-chat-b"),
            "local-assistant-task-b"
        )
        .unwrap());
        assert!(!release_after_verified_completion(
            &db,
            "local-assistant-chat-a",
            "fence",
            "other-owner"
        )
        .unwrap());
        assert!(mark_unknown(&db, "local-assistant-chat-a", "fence", "owner").unwrap());
        assert!(admission_fenced(&db, Some("local-assistant-chat-a"), "later-task").unwrap());
        assert!(!release_after_verified_completion(
            &db,
            "local-assistant-chat-a",
            "wrong-fence",
            "owner"
        )
        .unwrap());
        assert!(
            release_after_verified_completion(&db, "local-assistant-chat-a", "fence", "owner")
                .unwrap()
        );
        assert!(!admission_fenced(&db, Some("local-assistant-chat-a"), "later-task").unwrap());
    }
}
