//! Durable execution identity for explicitly read-only tasks.
//!
//! A resume envelope grants no new permissions. Its objective is held in the
//! validated checkpoint; credentials remain in the provider configuration.

use std::path::{Path, PathBuf};

use evohime_model_gateway::ReasoningEffort;
use evohime_permissions::PermissionMode;
use serde::{Deserialize, Serialize};

use crate::core_protocol::{IsolationMode, SessionBinding};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct ReadOnlyRunEnvelope {
    pub run_id: String,
    pub task_id: String,
    pub workspace: PathBuf,
    pub workspace_path: PathBuf,
    pub workspace_scope_id: String,
    #[serde(default)]
    pub conversation: Option<crate::resume_conversation::ResumeConversation>,
    #[serde(default)]
    pub goal_id: Option<String>,
    pub objective_hash: String,
    pub provider: Option<String>,
    pub profile_id: Option<String>,
    pub model: Option<String>,
    pub reasoning_effort: Option<ReasoningEffort>,
}

impl ReadOnlyRunEnvelope {
    pub fn new(
        run_id: &str,
        task_id: &str,
        workspace: &Path,
        objective: &str,
        binding: &SessionBinding,
    ) -> Option<Self> {
        if binding.permission_mode != Some(PermissionMode::Deny)
            || binding.pinned_workspace.is_some()
            || binding.isolation_mode != IsolationMode::SharedWorkspace
            || objective.trim().is_empty()
            || objective.trim().chars().count() > 4096
        {
            return None;
        }
        Some(Self {
            run_id: run_id.into(),
            task_id: task_id.into(),
            workspace: workspace.canonicalize().ok()?,
            workspace_path: workspace.to_owned(),
            workspace_scope_id: crate::task_memory::workspace_scope_id(workspace),
            conversation: None,
            goal_id: None,
            objective_hash: crate::sha256_hex(objective.trim().as_bytes()),
            provider: binding.provider.clone(),
            profile_id: binding.profile_id.clone(),
            model: binding.model.clone(),
            reasoning_effort: binding.reasoning_effort,
        })
    }

    /// Returns a restrictive binding only for the original workspace and objective.
    pub fn binding_for(&self, workspace: &Path, objective: &str) -> Option<SessionBinding> {
        if workspace.canonicalize().ok()? != self.workspace
            || crate::sha256_hex(objective.trim().as_bytes()) != self.objective_hash
        {
            return None;
        }
        Some(SessionBinding {
            provider: self.provider.clone(),
            profile_id: self.profile_id.clone(),
            model: self.model.clone(),
            permission_mode: Some(PermissionMode::Deny),
            isolation_mode: IsolationMode::SharedWorkspace,
            reasoning_effort: self.reasoning_effort,
            pinned_workspace: None,
        })
    }
}

/// Verifies the persisted envelope against the current checkpoint and the
/// interrupted effect. Only the fenced read-only execution path writes it.
pub(crate) fn verified_envelope(
    database: &evohime_local_storage::LocalDatabase,
    task_id: &str,
    run_id: &str,
) -> Result<Option<(ReadOnlyRunEnvelope, String)>, evohime_local_storage::StorageError> {
    use rusqlite::OptionalExtension;
    let payload: Option<Vec<u8>> = database
        .connection()
        .query_row(
            "SELECT payload FROM events WHERE task_id = ?1 AND event_type = 'task.resume.envelope'
         ORDER BY sequence_id DESC LIMIT 1",
            [task_id],
            |row| row.get(0),
        )
        .optional()?;
    let Some(payload) = payload else {
        return Ok(None);
    };
    let Ok(envelope) = serde_json::from_slice::<ReadOnlyRunEnvelope>(&payload) else {
        return Ok(None);
    };
    if envelope.task_id != task_id
        || envelope.run_id != run_id
        || crate::task_memory::workspace_scope_id(&envelope.workspace_path)
            != envelope.workspace_scope_id
        || envelope.workspace_path.canonicalize().ok().as_ref() != Some(&envelope.workspace)
    {
        return Ok(None);
    }
    let store = crate::task_checkpoint::TaskCheckpointStore::new(database.connection());
    let Some(checkpoint) = store.latest_valid_for_chat(&envelope.workspace_scope_id, task_id)?
    else {
        return Ok(None);
    };
    if let Some(goal_id) = envelope.goal_id.as_deref() {
        if !goal_binding_matches(database, task_id, Some(goal_id), Some(goal_id))? {
            return Ok(None);
        }
    }
    if let Some(conversation) = &envelope.conversation {
        if !crate::resume_conversation::valid(
            database,
            conversation,
            task_id,
            &envelope.workspace_path,
            &checkpoint.objective,
        )? {
            return Ok(None);
        }
    }
    if checkpoint.status != crate::task_checkpoint::CheckpointStatus::InProgress
        || envelope
            .binding_for(&envelope.workspace, &checkpoint.objective)
            .is_none()
    {
        return Ok(None);
    }
    Ok(Some((envelope, checkpoint.objective)))
}

/// A durable queue entry is represented by the reconciled interrupted effect
/// and a claim event. A claim can be retried after a crash until a newer run
/// exists. At most one automatic retry is permitted for a task.
pub(crate) fn pending_read_only_resumes(
    database: &evohime_local_storage::LocalDatabase,
    claim_new: bool,
) -> Result<Vec<(ReadOnlyRunEnvelope, String)>, evohime_local_storage::StorageError> {
    use rusqlite::OptionalExtension;
    let candidates = {
        let mut query = database.connection().prepare(
            "SELECT e.task_id, e.run_id FROM agent_run_effects e
             JOIN agent_run_reconciliations r ON r.effect_id = e.effect_id
             WHERE e.state = 'completed_failure' AND r.state = 'reconciled_failed'
               AND r.verifier = 'read_only_resume_v1'
               AND e.rowid = (SELECT MAX(n.rowid) FROM agent_run_effects n WHERE n.task_id = e.task_id)"
        )?;
        let rows = query.query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })?;
        rows.collect::<Result<Vec<_>, _>>()?
    };
    let mut pending = Vec::new();
    for (task_id, run_id) in candidates {
        let Some((envelope, objective)) = verified_envelope(database, &task_id, &run_id)? else {
            continue;
        };
        let terminal: bool = database.connection().query_row(
            "SELECT EXISTS(SELECT 1 FROM events WHERE task_id = ?1
              AND event_type IN ('task.completed','task.failed','task.stopped','task.cancelled')
              AND sequence_id > (SELECT MAX(sequence_id) FROM events
                 WHERE task_id = ?1 AND event_type = 'task.resume.envelope'))",
            [&task_id],
            |row| row.get(0),
        )?;
        if terminal {
            continue;
        }
        let claim: Option<Vec<u8>> = database.connection().query_row(
            "SELECT payload FROM events WHERE task_id = ?1 AND event_type = 'task.resume.claimed'
             ORDER BY sequence_id DESC LIMIT 1",
            [&task_id], |row| row.get(0),
        ).optional()?;
        if let Some(claim) = claim {
            if claim != run_id.as_bytes() {
                continue;
            }
        } else if claim_new {
            database.append_event(&task_id, "task.resume.claimed", run_id.as_bytes())?;
        } else {
            continue;
        }
        pending.push((envelope, objective));
    }
    Ok(pending)
}

/// A goal may be supplied by the original request or created during it.
/// Only the latest durable continuation for this task may supply its identity.
pub(crate) fn goal_binding_matches(
    database: &evohime_local_storage::LocalDatabase,
    task_id: &str,
    original: Option<&str>,
    requested: Option<&str>,
) -> Result<bool, evohime_local_storage::StorageError> {
    use rusqlite::OptionalExtension;
    let durable: Option<Option<String>> = database
        .connection()
        .query_row(
            "SELECT goal_id FROM continuation_runs WHERE task_id = ?1
         ORDER BY updated_at_ms DESC, rowid DESC LIMIT 1",
            [task_id],
            |row| row.get(0),
        )
        .optional()?;
    Ok(match durable {
        Some(goal) => {
            goal.as_deref() == requested && original.is_none_or(|id| goal.as_deref() == Some(id))
        }
        None => original.is_none() && requested.is_none(),
    })
}

/// Confirms that an explicitly requested goal belongs to this workspace and chat.
pub(crate) fn goal_in_scope(
    database: &evohime_local_storage::LocalDatabase,
    goal_id: &str,
    workspace: &Path,
    conversation: Option<&crate::core_protocol::ConversationTaskContext>,
) -> Result<bool, evohime_local_storage::StorageError> {
    let store = evohime_local_storage::goal::GoalStore::new(database.connection());
    let Some(goal) = store.get(goal_id)? else {
        return Ok(false);
    };
    let scope = crate::goal::workspace_id_from_path(&workspace.to_string_lossy());
    Ok(goal.workspace_id == scope
        && goal.status == evohime_local_storage::goal::GoalStatus::Active
        && goal
            .chat_id
            .as_deref()
            .is_none_or(|id| conversation.is_some_and(|c| c.conversation_id == id)))
}

/// Checks a previously queued resume before bypassing a blocked checkpoint.
pub(crate) fn claimed_resume_matches(
    database: &evohime_local_storage::LocalDatabase,
    task_id: &str,
    workspace: &Path,
    objective: &str,
    binding: Option<&SessionBinding>,
    conversation: Option<&crate::core_protocol::ConversationTaskContext>,
    goal_id: Option<&str>,
) -> Result<bool, evohime_local_storage::StorageError> {
    for (envelope, original) in pending_read_only_resumes(database, false)? {
        if envelope.task_id == task_id
            && envelope.binding_for(workspace, objective).as_ref() == binding
            && binding.is_some()
            && envelope.conversation.as_ref().map(|c| &c.context) == conversation
            && original.trim() == objective.trim()
            && goal_binding_matches(database, task_id, envelope.goal_id.as_deref(), goal_id)?
        {
            return Ok(true);
        }
    }
    Ok(false)
}

impl crate::TaskCoordinator {
    /// Dispatches durable, reconciled read-only and local-file continuations on startup.
    /// Claims remain retryable until a newer effect is recorded.
    pub async fn resume_reconciled_tasks(
        &self,
        journal: &crate::EventJournal,
    ) -> Result<usize, evohime_local_storage::StorageError> {
        let pending = {
            let database = journal.database().lock().await;
            pending_read_only_resumes(&database, true)?
        };
        let mut dispatched = 0;
        for (envelope, objective) in pending {
            let Some(binding) = envelope.binding_for(&envelope.workspace, &objective) else {
                continue;
            };
            let (allowed, reopened) =
                reopen_verified_continuation(journal, &envelope.task_id).await?;
            if !allowed {
                continue;
            }
            let task_id = envelope.task_id.clone();
            let goal_id = reopened_goal_id(journal, reopened.as_deref()).await?;
            let command = crate::CoreCommand::StartTask {
                task_id: envelope.task_id,
                prompt: objective,
                workspace_root: Some(envelope.workspace_path),
                hive_project_root: None,
                hive_project_id: None,
                preferred_route_hint: None,
                conversation: envelope.conversation.map(|c| c.context),
                goal_id,
                session_binding: Some(binding),
            };
            if self.dispatch(command).await.is_ok() {
                dispatched += 1;
            } else {
                refence_continuation(journal, &task_id, reopened.as_deref()).await?;
            }
        }
        let pending_files =
            crate::file_effect_recovery::pending_mutation_resumes(journal, true).await?;
        for (envelope, objective, _) in pending_files {
            let (allowed, reopened) =
                reopen_verified_continuation(journal, &envelope.task_id).await?;
            if !allowed {
                continue;
            }
            let task_id = envelope.task_id.clone();
            let goal_id = reopened_goal_id(journal, reopened.as_deref()).await?;
            let command = crate::CoreCommand::StartTask {
                task_id: envelope.task_id,
                prompt: objective,
                workspace_root: Some(envelope.workspace_path),
                hive_project_root: None,
                hive_project_id: None,
                preferred_route_hint: None,
                conversation: envelope.conversation.map(|c| c.context),
                goal_id,
                session_binding: Some(envelope.binding),
            };
            if self.dispatch(command).await.is_ok() {
                dispatched += 1;
            } else {
                refence_continuation(journal, &task_id, reopened.as_deref()).await?;
            }
        }
        Ok(dispatched)
    }
}

async fn reopened_goal_id(
    journal: &crate::EventJournal,
    run_id: Option<&str>,
) -> Result<Option<String>, evohime_local_storage::StorageError> {
    let Some(run_id) = run_id else {
        return Ok(None);
    };
    let database = journal.database().lock().await;
    Ok(database.connection().query_row(
        "SELECT goal_id FROM continuation_runs WHERE run_id=?1 AND state='running'",
        [run_id],
        |row| row.get::<_, Option<String>>(0),
    )?)
}

// Called only for a verified, durably claimed resume envelope. Preserve the
// original counters and policy; a blocked run cannot acquire a fresh budget.
async fn reopen_verified_continuation(
    journal: &crate::EventJournal,
    task_id: &str,
) -> Result<(bool, Option<String>), evohime_local_storage::StorageError> {
    use rusqlite::OptionalExtension;
    let database = journal.database().lock().await;
    let connection = database.connection();
    let run: Option<(String, bool)> = connection.query_row(
        "SELECT r.run_id, (r.state='blocked' AND r.stop_reason='core_restart_requires_explicit_resume'
          AND r.continuation_index < r.max_continuations AND r.used_model_turns < r.max_model_turns
          AND (r.token_budget IS NULL OR r.token_used < r.token_budget)
          AND (r.cost_budget_micros IS NULL OR r.cost_used_micros < r.cost_budget_micros)
          AND (r.goal_id IS NULL OR EXISTS(SELECT 1 FROM goals g WHERE g.id=r.goal_id AND g.status='active')))
         FROM continuation_runs r WHERE r.task_id=?1 ORDER BY r.updated_at_ms DESC LIMIT 1",
        [task_id], |row| Ok((row.get(0)?, row.get::<_, Option<bool>>(1)?.unwrap_or(false))),
    ).optional()?;
    let Some((run_id, allowed)) = run else {
        return Ok((true, None));
    };
    if !allowed {
        return Ok((false, None));
    }
    let changed = evohime_local_storage::domains::runs::transition_run(
        connection,
        &run_id,
        "blocked",
        "running",
        None,
        crate::task_memory::now_millis() as i64,
    )?;
    Ok((changed, changed.then_some(run_id)))
}

async fn refence_continuation(
    journal: &crate::EventJournal,
    _task_id: &str,
    run_id: Option<&str>,
) -> Result<(), evohime_local_storage::StorageError> {
    if let Some(run_id) = run_id {
        let database = journal.database().lock().await;
        evohime_local_storage::domains::runs::transition_run(
            database.connection(),
            run_id,
            "running",
            "blocked",
            Some("core_restart_requires_explicit_resume"),
            crate::task_memory::now_millis() as i64,
        )?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn interrupted_read_only_run_is_claimed_once_and_cancellation_blocks_it() {
        let path = std::env::temp_dir().join(format!("evohime-resume-{}.db", uuid::Uuid::new_v4()));
        let journal = crate::EventJournal::open(&path).expect("journal opens");
        let workspace = Path::new(".").canonicalize().expect("workspace exists");
        let binding = SessionBinding {
            permission_mode: Some(PermissionMode::Deny),
            ..Default::default()
        };
        let mut envelope = ReadOnlyRunEnvelope::new(
            "run-1",
            "task-1",
            &workspace,
            "Inspect the project",
            &binding,
        )
        .expect("read-only envelope");
        envelope.goal_id = Some("goal-1".into());
        crate::task_checkpoint::TaskCheckpointRuntime::new(journal.clone())
            .capture_started("task-1", &workspace, "Inspect the project")
            .await
            .expect("checkpoint");
        journal
            .record_audit(
                "task-1",
                "task.resume.envelope",
                &serde_json::to_vec(&envelope).expect("serialize envelope"),
            )
            .await
            .expect("persist envelope");
        journal
            .begin_agent_run("run-1", "task-1", "intent")
            .await
            .expect("begin run");
        let goal = crate::goal::GoalV1 {
            id: "goal-1".into(),
            version: 1,
            workspace_id: crate::goal::workspace_id_from_path(&workspace.to_string_lossy()),
            chat_id: Some("chat-1".into()),
            objective: "Inspect the project".into(),
            success_criteria: vec![crate::goal::GoalCriterionV1::new(
                "c1",
                crate::goal::GoalCriterionKind::Manual,
                "Inspect project",
            )],
            status: crate::goal::GoalStatus::Active,
            progress_summary: "Inspection pending".into(),
            completed_criteria: Vec::new(),
            remaining_criteria: Vec::new(),
            blockers: Vec::new(),
            next_action: None,
            workflow_run_ids: Vec::new(),
            child_run_ids: Vec::new(),
            checkpoint_id: None,
            token_budget: None,
            cost_budget_micros: None,
            continuation_budget: Some(2),
            created_at_ms: 1,
            updated_at_ms: 1,
            created_by: "core".into(),
            updated_by: "core".into(),
            content_hash: String::new(),
        };
        crate::goal::GoalRuntime::new(journal.clone())
            .create(
                &goal,
                crate::goal::GoalCommand::new("core", "create-goal", &"a".repeat(64)),
            )
            .await
            .expect("goal");
        {
            let database = journal.database().lock().await;
            let chat = crate::core_protocol::ConversationTaskContext {
                conversation_id: "chat-1".into(),
                before_sequence: 1,
            };
            assert!(
                goal_in_scope(&database, "goal-1", &workspace, Some(&chat)).expect("goal scope")
            );
            assert!(!goal_in_scope(&database, "goal-1", &workspace, None).expect("goal scope"));
            database.connection().execute(
                "INSERT INTO continuation_policies (policy_id,revision,owner_scope,actor,enabled,canonical_json,content_hash,created_at_ms,updated_at_ms) VALUES ('policy',1,'scope','core',1,?1,'hash',1,1)",
                [b"{}".as_slice()],
            ).expect("policy");
            database.connection().execute(
                "INSERT INTO continuation_runs (run_id,idempotency_key,task_id,owner_scope,policy_id,policy_revision,policy_hash,goal_id,state,continuation_index,max_continuations,max_model_turns,created_at_ms,updated_at_ms) VALUES ('continuation','key','task-1','scope','policy',1,'hash','goal-1','running',1,2,8,1,1)",
                [],
            ).expect("continuation");
        }
        journal
            .recover_continuation_runs()
            .await
            .expect("fence continuation");
        journal
            .recover_and_reconcile_after_restart()
            .await
            .expect("reconcile");
        {
            let database = journal.database().lock().await;
            assert!(pending_read_only_resumes(&database, false)
                .expect("read queue")
                .is_empty());
            assert_eq!(
                pending_read_only_resumes(&database, true)
                    .expect("claim")
                    .len(),
                1
            );
            assert!(claimed_resume_matches(
                &database,
                "task-1",
                &workspace,
                "Inspect the project",
                Some(&binding),
                None,
                Some("goal-1"),
            )
            .expect("check claim"));
            assert!(!claimed_resume_matches(
                &database,
                "task-1",
                &workspace,
                "Inspect the project",
                Some(&binding),
                None,
                Some("another-goal"),
            )
            .expect("reject substituted goal"));
        }
        let (allowed, reopened) = reopen_verified_continuation(&journal, "task-1")
            .await
            .expect("reopen verified claim");
        assert!(allowed);
        assert_eq!(reopened.as_deref(), Some("continuation"));
        assert_eq!(
            reopened_goal_id(&journal, reopened.as_deref())
                .await
                .expect("goal binding")
                .as_deref(),
            Some("goal-1")
        );
        {
            let database = journal.database().lock().await;
            let (state, index): (String, i64) = database.connection().query_row(
                "SELECT state,continuation_index FROM continuation_runs WHERE run_id='continuation'", [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            ).expect("read continuation");
            assert_eq!((state.as_str(), index), ("running", 1));
        }
        refence_continuation(&journal, "task-1", reopened.as_deref())
            .await
            .expect("refence");
        {
            let database = journal.database().lock().await;
            database.connection().execute(
                "UPDATE continuation_runs SET continuation_index=max_continuations WHERE run_id='continuation'", [],
            ).expect("exhaust budget");
        }
        assert!(
            !reopen_verified_continuation(&journal, "task-1")
                .await
                .expect("check budget")
                .0
        );
        journal
            .record_audit("task-1", "task.cancelled", b"{}")
            .await
            .expect("cancel");
        let database = journal.database().lock().await;
        assert!(pending_read_only_resumes(&database, true)
            .expect("read queue")
            .is_empty());
    }

    #[test]
    fn writable_binding_cannot_create_envelope() {
        let binding = SessionBinding {
            permission_mode: Some(PermissionMode::Allow),
            ..Default::default()
        };
        assert!(
            ReadOnlyRunEnvelope::new("run", "task", Path::new("."), "objective", &binding)
                .is_none()
        );
    }

    #[test]
    fn binding_is_restricted_and_objective_cannot_change() {
        let binding = SessionBinding {
            permission_mode: Some(PermissionMode::Deny),
            ..Default::default()
        };
        let envelope =
            ReadOnlyRunEnvelope::new("run", "task", Path::new("."), "objective", &binding)
                .expect("workspace exists");
        assert!(envelope.binding_for(Path::new("."), "different").is_none());
        assert_eq!(
            envelope
                .binding_for(Path::new("."), "objective")
                .and_then(|b| b.permission_mode),
            Some(PermissionMode::Deny)
        );
    }
}
