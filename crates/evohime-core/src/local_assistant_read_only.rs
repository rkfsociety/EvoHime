//! The reserved ordinary API task namespace can only narrow authority.
//! The durable admission receipt is necessary, but never substitutes for the
//! independent read-only ceiling used by the agent and tool registry.

pub(crate) fn is_task(task_id: &str) -> bool {
    task_id.starts_with("local-assistant-task-")
}

/// Whether this admitted task uses the historical read-only executor fence.
/// The caller still performs `is_task` admission checks for every mode before
/// this value is used to configure tools.
pub(crate) fn is_read_only_task(task_id: &str, binding: Option<&crate::SessionBinding>) -> bool {
    if crate::local_assistant_selected_seed::seed(task_id).is_some() {
        return binding.is_none_or(|value| {
            value.permission_mode != Some(evohime_permissions::PermissionMode::Allow)
                && value.permission_mode != Some(evohime_permissions::PermissionMode::Ask)
        });
    }
    is_task(task_id)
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
        || conversation_id.is_some_and(|chat| {
            crate::local_assistant_followup::matches_chat(task_id, chat)
                || crate::local_assistant_selected_seed::matches_chat(task_id, chat)
        })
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

pub(crate) fn binding_allowed_for_task(
    task_id: &str,
    binding: Option<&crate::SessionBinding>,
) -> bool {
    if crate::local_assistant_selected_seed::seed(task_id).is_some() {
        return selected_binding(binding);
    }
    if crate::local_assistant_followup::task_ids(task_id).is_none() {
        return seed(task_id).is_some() && binding_allowed(binding);
    }
    binding.is_some_and(|b| {
        b.permission_mode == Some(evohime_permissions::PermissionMode::Deny)
            && b.provider.as_deref() == Some("openai_compatible")
            && b.profile_id.as_deref() == Some("rout")
            && b.model
                .as_deref()
                .is_some_and(crate::local_assistant_selected_seed::valid_selected_model)
            && b.reasoning_effort.is_none()
            && b.pinned_workspace.is_none()
            && b.isolation_mode == crate::IsolationMode::SharedWorkspace
    })
}
fn selected_binding(binding: Option<&crate::SessionBinding>) -> bool {
    binding.is_some_and(|b| {
        matches!(
            b.permission_mode,
            Some(
                evohime_permissions::PermissionMode::Deny
                    | evohime_permissions::PermissionMode::Ask
                    | evohime_permissions::PermissionMode::Allow
            )
        ) && b.provider.as_deref() == Some("openai_compatible")
            && b.profile_id.as_deref() == Some("rout")
            && b.model
                .as_deref()
                .is_some_and(crate::local_assistant_selected_seed::valid_selected_model)
            && b.reasoning_effort.is_none()
            && b.pinned_workspace.is_none()
            && b.isolation_mode == crate::IsolationMode::SharedWorkspace
    })
}

pub(crate) fn requires_pinned_gateway(task_id: &str) -> bool {
    crate::local_assistant_followup::task_ids(task_id).is_some()
        || crate::local_assistant_selected_seed::seed(task_id).is_some()
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct PinnedAuthority {
    pub route: crate::local_assistant_followup::Authority,
    pub settings_digest: Option<String>,
    pub intent_digest: Option<String>,
    pub goal_digest: Option<String>,
    pub permission_mode: Option<evohime_permissions::PermissionMode>,
    pub owner_write_policy: Option<crate::local_assistant_selected_seed::OwnerWritePolicyReceipt>,
}

pub(crate) async fn pinned_authority(
    journal: &crate::EventJournal,
    task_id: &str,
    chat: &str,
    workspace: &std::path::Path,
) -> Option<PinnedAuthority> {
    if crate::local_assistant_followup::task_ids(task_id).is_some() {
        return followup_authority(journal, task_id, chat, workspace)
            .await
            .map(|route| PinnedAuthority {
                route,
                settings_digest: None,
                intent_digest: None,
                goal_digest: None,
                permission_mode: Some(evohime_permissions::PermissionMode::Deny),
                owner_write_policy: None,
            });
    }
    let db = journal.database().lock().await;
    let selected = crate::local_assistant_selected_seed::admitted_authority(
        &db,
        task_id,
        chat,
        workspace.to_str()?,
    )?;
    Some(PinnedAuthority {
        route: selected.route,
        settings_digest: Some(selected.settings_digest),
        intent_digest: Some(selected.intent_digest),
        goal_digest: Some(selected.goal_digest),
        permission_mode: Some(selected.permission_mode.core_mode()),
        owner_write_policy: selected.owner_write_policy,
    })
}

pub(crate) fn admitted_for_binding_now(
    journal: &crate::EventJournal,
    task_id: &str,
    chat: &str,
    workspace: &std::path::Path,
    binding: Option<&crate::SessionBinding>,
) -> bool {
    if !binding_allowed_for_task(task_id, binding)
        || crate::local_assistant_selected_seed::seed(task_id).is_none()
    {
        return false;
    }
    let Ok(db) = journal.database().try_lock() else {
        return false;
    };
    let Some(authority) = crate::local_assistant_selected_seed::admitted_authority(
        &db,
        task_id,
        chat,
        &workspace.to_string_lossy(),
    ) else {
        return false;
    };
    if binding.and_then(|value| value.model.as_deref()) != Some(authority.route.model.as_str())
        || binding.and_then(|value| value.permission_mode)
            != Some(authority.permission_mode.core_mode())
    {
        return false;
    }
    match authority.permission_mode {
        crate::local_assistant_selected_seed::PermissionSelection::Full => {
            let Some(receipt) = authority.owner_write_policy.as_ref() else {
                return false;
            };
            crate::local_assistant_selected_write_policy_receipt_matches(
                &db,
                &authority.route.connection_id,
                authority.route.grant_revision,
                receipt,
                crate::task_memory::now_millis() as i64,
            )
        }
        crate::local_assistant_selected_seed::PermissionSelection::Ask
        | crate::local_assistant_selected_seed::PermissionSelection::ReadOnly => {
            authority.owner_write_policy.is_none()
        }
    }
}

pub(crate) async fn admitted_for_binding(
    journal: &crate::EventJournal,
    task_id: &str,
    chat: &str,
    workspace: &std::path::Path,
    binding: Option<&crate::SessionBinding>,
) -> bool {
    if !binding_allowed_for_task(task_id, binding) {
        return false;
    }
    if requires_pinned_gateway(task_id) {
        let Some(authority) = pinned_authority(journal, task_id, chat, workspace).await else {
            return false;
        };
        let route_and_mode = binding.and_then(|b| b.model.as_deref())
            == Some(authority.route.model.as_str())
            && binding.and_then(|b| b.permission_mode) == authority.permission_mode;
        if !route_and_mode {
            return false;
        }
        return match authority.permission_mode {
            Some(evohime_permissions::PermissionMode::Allow) => {
                let Some(receipt) = authority.owner_write_policy.as_ref() else {
                    return false;
                };
                let db = journal.database().lock().await;
                crate::local_assistant_selected_write_policy_receipt_matches(
                    &db,
                    &authority.route.connection_id,
                    authority.route.grant_revision,
                    receipt,
                    crate::task_memory::now_millis() as i64,
                )
            }
            Some(evohime_permissions::PermissionMode::Ask)
            | Some(evohime_permissions::PermissionMode::Deny) => {
                authority.owner_write_policy.is_none()
            }
            None => false,
        };
    }
    admitted(journal, task_id, chat, workspace).await
}

pub(crate) async fn followup_authority(
    journal: &crate::EventJournal,
    task_id: &str,
    chat: &str,
    workspace: &std::path::Path,
) -> Option<crate::local_assistant_followup::Authority> {
    use crate::local_assistant_followup as provenance;
    if !provenance::matches_chat(task_id, chat) {
        return None;
    }
    let message = provenance::message_for(task_id)?;
    let workspace = workspace.to_str()?;
    let db = journal.database().lock().await;
    if crate::local_assistant_chat_lifecycle::admission_fenced(db.connection(), Some(chat), task_id)
        .unwrap_or(true)
    {
        return None;
    }
    let (a,project,digest,version)=db.connection().query_row("SELECT f.connection_id,f.operation_id,f.grant_revision,f.origin_task_id,f.route,f.model,f.route_identity,f.project_id,f.identity_digest,f.project_version FROM local_assistant_followup_requests f JOIN ordinary_chat_turn_queue q ON q.task_id=f.task_id WHERE f.task_id=?1 AND f.chat_id=?2 AND f.message_id=?3 AND q.conversation_id=?2 AND q.client_message_id=?3 AND q.state='dispatched'",rusqlite::params![task_id,chat,message],|r|Ok((provenance::Authority{connection_id:r.get(0)?,operation_id:r.get(1)?,grant_revision:r.get(2)?,origin_task_id:r.get(3)?,route:r.get(4)?,model:r.get(5)?,route_identity:r.get(6)?},r.get::<_,String>(7)?,r.get::<_,String>(8)?,r.get::<_,i64>(9)?))).ok()?;
    let record = db.get_project(&project).ok().flatten()?;
    let identity = crate::typed_agent_handoff_contract::resolve_project_identity(&record).ok()?;
    if record.workspace_path != workspace
        || identity.identity_digest != digest
        || identity.project_version != version
    {
        return None;
    }
    let workspace_id = crate::task_memory::project_scope_id(workspace);
    if !provenance::lineage(
        db.connection(),
        &a,
        chat,
        &project,
        &digest,
        version,
        &workspace_id,
    ) || !evohime_local_storage::domains::audit::is_bound_message_dispatched(
        db.connection(),
        task_id,
        chat,
        &message,
        &workspace_id,
    )
    .unwrap_or(false)
    {
        return None;
    }
    Some(a)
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
    if crate::local_assistant_followup::task_ids(task_id).is_some() {
        return followup_authority(journal, task_id, conversation_id, workspace)
            .await
            .is_some();
    }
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
    if crate::local_assistant_chat_lifecycle::admission_fenced(
        db.connection(),
        Some(conversation_id),
        task_id,
    )
    .unwrap_or(true)
    {
        return false;
    }
    if crate::local_assistant_selected_seed::selected_origin(db.connection(), conversation_id)
        .unwrap_or(true)
    {
        return false;
    }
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

    #[test]
    fn selected_seed_binding_has_no_model_or_effort_fallback() {
        let task = "local-assistant-task-selected-11111111-1111-4111-8111-111111111111";
        let mut b = crate::SessionBinding {
            provider: Some("openai_compatible".into()),
            profile_id: Some("rout".into()),
            model: Some("qwen/qwen4-35b".into()),
            permission_mode: Some(evohime_permissions::PermissionMode::Deny),
            ..Default::default()
        };
        assert!(binding_allowed_for_task(task, Some(&b)));
        assert!(requires_pinned_gateway(task));
        assert!(!binding_allowed_for_task(task, None));
        assert!(!binding_allowed_for_task(
            "local-assistant-task-11111111-1111-4111-8111-111111111111",
            Some(&b)
        ));
        assert!(!binding_allowed(Some(&b)));
        b.model = Some("different-model".into());
        assert!(!binding_allowed_for_task(task, Some(&b)));
        b.model = Some("fixture/other-model".into());
        assert!(binding_allowed_for_task(task, Some(&b)));
        assert!(requires_pinned_gateway(task));
        b.model = Some("fixture/model@fastest".into());
        assert!(!binding_allowed_for_task(task, Some(&b)));
        b.model = Some("qwen/qwen4-35b".into());
        b.permission_mode = Some(evohime_permissions::PermissionMode::Allow);
        assert!(binding_allowed_for_task(task, Some(&b)));
        assert!(!is_read_only_task(task, Some(&b)));
        b.permission_mode = Some(evohime_permissions::PermissionMode::Ask);
        assert!(binding_allowed_for_task(task, Some(&b)));
        assert!(!is_read_only_task(task, Some(&b)));
        b.permission_mode = Some(evohime_permissions::PermissionMode::Deny);
        assert!(is_read_only_task(task, Some(&b)));
    }

    #[test]
    fn signed_followup_binding_is_independent_and_never_raises_access() {
        let task="local-assistant-task-followup-11111111-1111-4111-8111-111111111111-22222222-2222-4222-8222-222222222222";
        let chat = "local-assistant-chat-11111111-1111-4111-8111-111111111111";
        assert!(exact_conversation(task, Some(chat)));
        assert!(!exact_conversation(
            task,
            Some("local-assistant-chat-22222222-2222-4222-8222-222222222222")
        ));
        let mut binding = crate::SessionBinding {
            provider: Some("openai_compatible".into()),
            profile_id: Some("rout".into()),
            model: Some("qwen/qwen4-35b".into()),
            permission_mode: Some(evohime_permissions::PermissionMode::Deny),
            ..Default::default()
        };
        assert!(binding_allowed_for_task(task, Some(&binding)));
        assert!(!binding_allowed(Some(&binding)));
        binding.permission_mode = Some(evohime_permissions::PermissionMode::Allow);
        assert!(!binding_allowed_for_task(task, Some(&binding)));
        binding.permission_mode = Some(evohime_permissions::PermissionMode::Deny);
        binding.model = Some("fixture/other-model".into());
        assert!(binding_allowed_for_task(task, Some(&binding)));
        binding.model = Some("fixture/model@fastest".into());
        assert!(!binding_allowed_for_task(task, Some(&binding)));
        binding.model = Some("fixture/other-model".into());
        binding.profile_id = Some("openrouter".into());
        assert!(!binding_allowed_for_task(task, Some(&binding)));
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
