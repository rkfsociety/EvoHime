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
    if envelope.task_id != task_id || envelope.run_id != run_id {
        return Ok(None);
    }
    let workspace_id = crate::task_memory::workspace_scope_id(&envelope.workspace);
    let store = crate::task_checkpoint::TaskCheckpointStore::new(database.connection());
    let Some(checkpoint) = store.latest_valid_for_chat(&workspace_id, task_id)? else {
        return Ok(None);
    };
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

/// Checks a previously queued resume before bypassing a blocked checkpoint.
pub(crate) fn claimed_resume_matches(
    database: &evohime_local_storage::LocalDatabase,
    task_id: &str,
    workspace: &Path,
    objective: &str,
    binding: Option<&SessionBinding>,
) -> Result<bool, evohime_local_storage::StorageError> {
    Ok(pending_read_only_resumes(database, false)?
        .into_iter()
        .any(|(envelope, original)| {
            envelope.task_id == task_id
                && envelope.binding_for(workspace, objective).as_ref() == binding
                && binding.is_some()
                && original.trim() == objective.trim()
        }))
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
            let command = crate::CoreCommand::StartTask {
                task_id: envelope.task_id,
                prompt: objective,
                workspace_root: Some(envelope.workspace),
                hive_project_root: None,
                hive_project_id: None,
                preferred_route_hint: None,
                conversation: None,
                goal_id: None,
                session_binding: Some(binding),
            };
            if self.dispatch(command).await.is_ok() {
                dispatched += 1;
            }
        }
        let pending_files =
            crate::file_effect_recovery::pending_mutation_resumes(journal, true).await?;
        for (envelope, objective, _) in pending_files {
            let command = crate::CoreCommand::StartTask {
                task_id: envelope.task_id,
                prompt: objective,
                workspace_root: Some(envelope.workspace),
                hive_project_root: None,
                hive_project_id: None,
                preferred_route_hint: None,
                conversation: None,
                goal_id: None,
                session_binding: Some(envelope.binding),
            };
            if self.dispatch(command).await.is_ok() {
                dispatched += 1;
            }
        }
        Ok(dispatched)
    }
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
        let envelope = ReadOnlyRunEnvelope::new(
            "run-1",
            "task-1",
            &workspace,
            "Inspect the project",
            &binding,
        )
        .expect("read-only envelope");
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
            )
            .expect("check claim"));
        }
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
