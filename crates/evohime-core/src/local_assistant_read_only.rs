//! The reserved ordinary API task namespace can only narrow authority.
//! The durable admission receipt is necessary, but never substitutes for the
//! independent read-only ceiling used by the agent and tool registry.

pub(crate) fn is_task(task_id: &str) -> bool {
    task_id.starts_with("local-assistant-task-")
}

fn seed(task_id: &str) -> Option<&str> {
    let value = task_id.strip_prefix("local-assistant-task-")?;
    let parsed = uuid::Uuid::parse_str(value).ok()?;
    (parsed.get_version_num() == 4
        && parsed.get_variant() == uuid::Variant::RFC4122
        && parsed.to_string() == value)
        .then_some(value)
}

pub(crate) fn exact_conversation(task_id: &str, conversation_id: Option<&str>) -> bool {
    seed(task_id)
        .is_some_and(|id| conversation_id == Some(format!("local-assistant-chat-{id}").as_str()))
}

pub(crate) fn binding_allowed(binding: Option<&crate::SessionBinding>) -> bool {
    binding.is_some_and(|binding| {
        binding.permission_mode == Some(evohime_permissions::PermissionMode::Deny)
            && binding.provider.is_none()
            && binding.profile_id.is_none()
            && binding.model.is_none()
            && binding.reasoning_effort.is_none()
            && binding.pinned_workspace.is_none()
            && binding.isolation_mode == crate::IsolationMode::SharedWorkspace
    })
}

/// Recheck the exact durable journal receipt before the first model call.
/// A guessed task prefix, missing receipt or dispatch-unknown row cannot gain
/// access. The prefix remains restrictive even if a legacy resume loses fields.
pub(crate) async fn admitted(
    journal: &crate::EventJournal,
    task_id: &str,
    conversation_id: &str,
    workspace: &std::path::Path,
) -> bool {
    let Some(id) = seed(task_id) else {
        return false;
    };
    if !exact_conversation(task_id, Some(conversation_id)) {
        return false;
    }
    let Some(workspace) = workspace.to_str() else {
        return false;
    };
    let message_id = format!("local-assistant-message-{id}");
    let db = journal.database().lock().await;
    let registration = db
        .connection()
        .query_row(
            "SELECT project_id,identity_digest,project_version FROM local_assistant_chat_requests
         WHERE task_id=?1 AND chat_id=?2 AND message_id=?3 AND state='admitted'",
            rusqlite::params![task_id, conversation_id, message_id],
            |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, i64>(2)?,
                ))
            },
        )
        .ok();
    let Some((project_id, digest, version)) = registration else {
        return false;
    };
    let Some(record) = db.get_project(&project_id).ok().flatten() else {
        return false;
    };
    if record.workspace_path != workspace {
        return false;
    }
    let Ok(identity) = crate::typed_agent_handoff_contract::resolve_project_identity(&record)
    else {
        return false;
    };
    if identity.identity_digest != digest || identity.project_version != version {
        return false;
    }
    evohime_local_storage::domains::audit::is_bound_message_dispatched(
        db.connection(),
        task_id,
        conversation_id,
        &message_id,
        &crate::task_memory::project_scope_id(workspace),
    )
    .unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn prefix_is_restrictive_even_for_malformed_or_changed_resume_binding() {
        let task = "local-assistant-task-12345678-1234-4234-8234-123456789abc";
        let chat = "local-assistant-chat-12345678-1234-4234-8234-123456789abc";
        assert!(is_task(task));
        assert!(is_task("local-assistant-task-malformed"));
        assert!(!is_task("ordinary-task"));
        assert!(exact_conversation(task, Some(chat)));
        assert!(!exact_conversation(task, None));
        assert!(!exact_conversation(task, Some("ordinary-chat")));
        assert!(!exact_conversation(
            "local-assistant-task-malformed",
            Some(chat)
        ));
        assert!(!binding_allowed(None));
        let mut binding = crate::SessionBinding {
            permission_mode: Some(evohime_permissions::PermissionMode::Deny),
            ..Default::default()
        };
        assert!(binding_allowed(Some(&binding)));
        binding.permission_mode = Some(evohime_permissions::PermissionMode::Allow);
        assert!(!binding_allowed(Some(&binding)));
        binding.permission_mode = Some(evohime_permissions::PermissionMode::Deny);
        binding.provider = Some("codex_cli".into());
        assert!(!binding_allowed(Some(&binding)));
    }

    #[tokio::test]
    async fn forged_prefix_without_durable_receipt_never_authorizes_read() {
        let dir = tempfile::tempdir().unwrap();
        let journal = crate::EventJournal::open(dir.path().join("journal.db")).unwrap();
        assert!(
            !admitted(
                &journal,
                "local-assistant-task-12345678-1234-4234-8234-123456789abc",
                "local-assistant-chat-12345678-1234-4234-8234-123456789abc",
                dir.path()
            )
            .await
        );
    }
}
