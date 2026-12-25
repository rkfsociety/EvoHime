//! Durable evidence for narrowly verifiable local file effects.
//!
//! Unknown tools, missing proofs, changed files and duplicate call identities
//! make a run ineligible for automatic recovery.

use std::collections::HashMap;
use std::path::Path;

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct MutationEnvelope {
    pub run_id: String,
    pub task_id: String,
    pub workspace: std::path::PathBuf,
    pub workspace_path: std::path::PathBuf,
    pub workspace_scope_id: String,
    #[serde(default)]
    pub conversation: Option<crate::resume_conversation::ResumeConversation>,
    #[serde(default)]
    pub goal_id: Option<String>,
    pub objective_hash: String,
    pub binding: crate::core_protocol::SessionBinding,
}

impl MutationEnvelope {
    pub fn new(
        run_id: &str,
        task_id: &str,
        workspace: &Path,
        objective: &str,
        binding: &crate::core_protocol::SessionBinding,
    ) -> Option<Self> {
        if task_id.parse::<uuid::Uuid>().ok()?.to_string() != task_id
            || binding.pinned_workspace.is_some()
            || binding.isolation_mode != crate::core_protocol::IsolationMode::SharedWorkspace
            || !matches!(
                binding.permission_mode,
                Some(
                    evohime_permissions::PermissionMode::Ask
                        | evohime_permissions::PermissionMode::Allow
                )
            )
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
            binding: binding.clone(),
        })
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct ToolIntent {
    pub call_id: String,
    pub tool: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct FileProof {
    pub call_id: String,
    pub tool: String,
    pub path: String,
    pub before: String,
    pub after: String,
    pub operation_hash: String,
}

async fn tracked(
    journal: &crate::EventJournal,
    task_id: &str,
) -> Result<bool, evohime_local_storage::StorageError> {
    let database = journal.database().lock().await;
    database.connection().query_row(
        "SELECT EXISTS(SELECT 1 FROM events WHERE task_id = ?1 AND event_type = 'task.file_recovery.envelope')",
        [task_id], |row| row.get(0),
    ).map_err(Into::into)
}

pub(crate) async fn record_intent_if_tracked(
    journal: &crate::EventJournal,
    task_id: &str,
    call_id: &str,
    tool: &str,
) -> Result<(), evohime_local_storage::StorageError> {
    if !tracked(journal, task_id).await? {
        return Ok(());
    }
    let payload = serde_json::to_vec(&ToolIntent {
        call_id: call_id.into(),
        tool: tool.into(),
    })?;
    journal
        .record_audit(task_id, "task.file_recovery.intent", &payload)
        .await?;
    Ok(())
}

pub(crate) async fn record_file_proof(
    journal: &crate::EventJournal,
    context: &evohime_tool_runtime::ToolContext,
    call_id: &str,
    tool: &str,
    input: &serde_json::Value,
) -> Result<(), evohime_local_storage::StorageError> {
    if !matches!(tool, "edit" | "write") || !tracked(journal, &context.task_id.to_string()).await? {
        return Ok(());
    }
    let proof = match tool {
        "edit" => evohime_tool_runtime::patch::preview_result_hash(context, input.clone())
            .await
            .ok(),
        "write" => {
            let path = input.get("path").and_then(|v| v.as_str());
            let expected = input.get("expected_hash").and_then(|v| v.as_str());
            let content = input.get("content").and_then(|v| v.as_str());
            if let (Some(path), Some(expected), Some(content)) = (path, expected, content) {
                match evohime_tool_runtime::revision_safe_workspace_files::read(context, path).await {
                    Ok((observed, _)) if observed.namespace == evohime_tool_runtime::revision_safe_workspace_files::Namespace::Workspace
                        && observed.content_hash == expected =>
                        Some((observed.path, observed.content_hash, crate::sha256_hex(content.as_bytes()))),
                    _ => None,
                }
            } else {
                None
            }
        }
        _ => None,
    };
    if proof.is_none() {
        let database = journal.database().lock().await;
        let resumed: bool = database.connection().query_row(
            "SELECT EXISTS(SELECT 1 FROM events WHERE task_id = ?1 AND event_type = 'task.resume.claimed')",
            [context.task_id.to_string()], |row| row.get(0),
        )?;
        if resumed {
            return Err(evohime_local_storage::StorageError::InvalidInput(
                "resumed file operation needs a verifiable existing revision".into(),
            ));
        }
    }
    if let Some((path, before, after)) = proof {
        // Ignore spelling of the logical path and fields ignored by the
        // tool's input schema when identifying a repeated operation.
        let operation = match tool {
            "edit" => serde_json::json!({
                "tool": tool, "path": path, "patch": input.get("patch"),
                "old_text": input.get("old_text"), "new_text": input.get("new_text"),
            }),
            _ => serde_json::json!({"tool": tool, "path": path, "content": input.get("content")}),
        };
        let operation_hash = crate::sha256_hex(&serde_json::to_vec(&operation)?);
        // A resumed model may submit the same replacement with a fresh
        // expected_hash. Reject it when the previous result is already present.
        let already_applied = {
            let database = journal.database().lock().await;
            let mut query = database.connection().prepare(
                "SELECT payload FROM events WHERE task_id = ?1
                 AND event_type = 'task.file_recovery.proof'
                 AND sequence_id < (SELECT MAX(sequence_id) FROM events
                    WHERE task_id = ?1 AND event_type = 'task.resume.claimed')
                 ORDER BY sequence_id DESC LIMIT 1024",
            )?;
            let rows = query.query_map([context.task_id.to_string()], |row| {
                row.get::<_, Vec<u8>>(0)
            })?;
            let mut found = false;
            for row in rows {
                let payload = row?;
                if let Ok(previous) = serde_json::from_slice::<FileProof>(&payload) {
                    if previous.path == path
                        && previous.after == before
                        && previous.operation_hash == operation_hash
                    {
                        found = true;
                        break;
                    }
                }
            }
            found
        };
        if already_applied {
            return Err(evohime_local_storage::StorageError::InvalidInput(
                "file effect already applied before recovery; read the current file".into(),
            ));
        }
        let payload = serde_json::to_vec(&FileProof {
            call_id: call_id.into(),
            tool: tool.into(),
            path,
            before,
            after,
            operation_hash,
        })?;
        journal
            .record_audit(
                &context.task_id.to_string(),
                "task.file_recovery.proof",
                &payload,
            )
            .await?;
    }
    Ok(())
}

/// Verifies the final state of each file. An unobserved final edit can be
/// retried only after a fresh read; a third revision blocks recovery.
pub(crate) fn reconcile_files(
    intents: &[ToolIntent],
    proofs: &[FileProof],
    workspace: &Path,
    task_id: uuid::Uuid,
) -> Option<Vec<(String, String)>> {
    let mut seen = HashMap::new();
    let mut latest: HashMap<&str, &FileProof> = HashMap::new();
    for intent in intents {
        if intent.call_id.is_empty() || seen.insert(intent.call_id.as_str(), ()).is_some() {
            return None;
        }
        if matches!(
            intent.tool.as_str(),
            "read"
                | "read_many"
                | "glob"
                | "list_dir"
                | "grep"
                | "file_stat"
                | "archive_list"
                | "archive_read"
        ) {
            continue;
        }
        if !matches!(intent.tool.as_str(), "edit" | "write") {
            return None;
        }
        let mut matching = proofs
            .iter()
            .filter(|p| p.call_id == intent.call_id && p.tool == intent.tool);
        let proof = matching.next()?;
        if matching.next().is_some() {
            return None;
        }
        if let Some(previous) = latest.insert(&proof.path, proof) {
            if previous.after != proof.before {
                return None;
            }
        }
    }
    if proofs
        .iter()
        .any(|p| !seen.contains_key(p.call_id.as_str()))
    {
        return None;
    }
    let context = evohime_tool_runtime::ToolContext {
        workspace_root: workspace.to_owned(),
        task_id,
        session_id: None,
        progress_tx: None,
        eva_workspace_root: None,
        self_development_profile: None,
        agent_depth: 0,
        self_development_test_gate: Default::default(),
    };
    let mut evidence = Vec::new();
    for (path, proof) in latest {
        let logical = format!("workspace/{path}");
        let (namespace, _, resolved) =
            evohime_tool_runtime::revision_safe_workspace_files::resolve_logical(
                &context, &logical, false,
            )
            .ok()?;
        if namespace != evohime_tool_runtime::revision_safe_workspace_files::Namespace::Workspace {
            return None;
        }
        use std::io::Read;
        let limit = evohime_tool_runtime::revision_safe_workspace_files::MAX_FILE_BYTES;
        let file = std::fs::File::open(resolved).ok()?;
        let mut bytes = Vec::new();
        file.take(limit as u64 + 1).read_to_end(&mut bytes).ok()?;
        if bytes.len() > limit {
            return None;
        }
        let observed = crate::sha256_hex(&bytes);
        let state = if observed == proof.after {
            "applied"
        } else if observed == proof.before {
            "not_applied"
        } else {
            return None;
        };
        evidence.push((path.to_owned(), state.to_owned()));
    }
    evidence.sort();
    Some(evidence)
}

struct MutationSnapshot {
    envelope: MutationEnvelope,
    objective: String,
    task_uuid: uuid::Uuid,
    intents: Vec<ToolIntent>,
    proofs: Vec<FileProof>,
}

/// Loads all intents and proofs for this exact interrupted run.
fn load_mutation(
    database: &evohime_local_storage::LocalDatabase,
    task_id: &str,
    run_id: &str,
) -> Result<Option<MutationSnapshot>, evohime_local_storage::StorageError> {
    use rusqlite::OptionalExtension;
    let row: Option<(i64, Vec<u8>)> = database
        .connection()
        .query_row(
            "SELECT sequence_id, payload FROM events WHERE task_id = ?1
         AND event_type = 'task.file_recovery.envelope' ORDER BY sequence_id DESC LIMIT 1",
            [task_id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?;
    let Some((sequence, payload)) = row else {
        return Ok(None);
    };
    let Ok(envelope) = serde_json::from_slice::<MutationEnvelope>(&payload) else {
        return Ok(None);
    };
    if envelope.task_id != task_id
        || envelope.run_id != run_id
        || crate::task_memory::workspace_scope_id(&envelope.workspace_path)
            != envelope.workspace_scope_id
        || envelope.binding.isolation_mode != crate::core_protocol::IsolationMode::SharedWorkspace
        || !matches!(
            envelope.binding.permission_mode,
            Some(
                evohime_permissions::PermissionMode::Ask
                    | evohime_permissions::PermissionMode::Allow
            )
        )
    {
        return Ok(None);
    }
    let Ok(task_uuid) = task_id.parse::<uuid::Uuid>() else {
        return Ok(None);
    };
    let store = crate::task_checkpoint::TaskCheckpointStore::new(database.connection());
    let Some(checkpoint) = store.latest_valid_for_chat(&envelope.workspace_scope_id, task_id)?
    else {
        return Ok(None);
    };
    if let Some(goal_id) = envelope.goal_id.as_deref() {
        if !crate::task_resume::goal_binding_matches(
            database,
            task_id,
            Some(goal_id),
            Some(goal_id),
        )? {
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
        || crate::sha256_hex(checkpoint.objective.trim().as_bytes()) != envelope.objective_hash
    {
        return Ok(None);
    }
    let mut statement = database.connection().prepare(
        "SELECT event_type, payload FROM events WHERE task_id = ?1 AND sequence_id > ?2
         AND event_type IN ('task.file_recovery.intent','task.file_recovery.proof')
         ORDER BY sequence_id LIMIT 1025",
    )?;
    let rows = statement
        .query_map(rusqlite::params![task_id, sequence], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, Vec<u8>>(1)?))
        })?
        .collect::<Result<Vec<_>, _>>()?;
    if rows.len() > 1024 {
        return Ok(None);
    }
    let mut intents = Vec::new();
    let mut proofs = Vec::new();
    for (kind, payload) in rows {
        match kind.as_str() {
            "task.file_recovery.intent" => match serde_json::from_slice(&payload) {
                Ok(intent) => intents.push(intent),
                Err(_) => return Ok(None),
            },
            "task.file_recovery.proof" => match serde_json::from_slice(&payload) {
                Ok(proof) => proofs.push(proof),
                Err(_) => return Ok(None),
            },
            _ => return Ok(None),
        }
    }
    if proofs.is_empty() {
        return Ok(None);
    }
    Ok(Some(MutationSnapshot {
        envelope,
        objective: checkpoint.objective,
        task_uuid,
        intents,
        proofs,
    }))
}

/// Verifies file contents on a blocking worker after releasing the database lock.
pub(crate) async fn verified_mutation(
    journal: &crate::EventJournal,
    task_id: &str,
    run_id: &str,
) -> Result<
    Option<(MutationEnvelope, String, Vec<(String, String)>)>,
    evohime_local_storage::StorageError,
> {
    let snapshot = {
        let database = journal.database().lock().await;
        load_mutation(&database, task_id, run_id)?
    };
    let Some(snapshot) = snapshot else {
        return Ok(None);
    };
    tokio::task::spawn_blocking(move || {
        let envelope = snapshot.envelope;
        if envelope.workspace_path.canonicalize().ok().as_ref() != Some(&envelope.workspace) {
            return None;
        }
        let evidence = reconcile_files(
            &snapshot.intents,
            &snapshot.proofs,
            &envelope.workspace,
            snapshot.task_uuid,
        )?;
        Some((envelope, snapshot.objective, evidence))
    })
    .await
    .map_err(|error| evohime_local_storage::StorageError::InvalidInput(error.to_string()))
}

/// Returns durable claims only when the current files still match the
/// reconciliation evidence recorded for the interrupted run.
pub(crate) async fn pending_mutation_resumes(
    journal: &crate::EventJournal,
    claim_new: bool,
) -> Result<
    Vec<(MutationEnvelope, String, Vec<(String, String)>)>,
    evohime_local_storage::StorageError,
> {
    use rusqlite::OptionalExtension;
    let candidates = {
        let database = journal.database().lock().await;
        let mut query = database.connection().prepare(
            "SELECT e.task_id, e.run_id, r.evidence_json FROM agent_run_effects e
             JOIN agent_run_reconciliations r ON r.effect_id = e.effect_id
             WHERE e.state = 'completed_failure' AND r.state = 'reconciled_failed'
               AND r.verifier = 'file_effects_resume_v1'
               AND e.rowid = (SELECT MAX(n.rowid) FROM agent_run_effects n WHERE n.task_id = e.task_id)"
        )?;
        let rows = query.query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, Vec<u8>>(2)?,
            ))
        })?;
        rows.collect::<Result<Vec<_>, _>>()?
    };
    let mut pending = Vec::new();
    for (task_id, run_id, recorded) in candidates {
        let Some((envelope, objective, evidence)) =
            verified_mutation(journal, &task_id, &run_id).await?
        else {
            continue;
        };
        let Ok(recorded) = serde_json::from_slice::<serde_json::Value>(&recorded) else {
            continue;
        };
        if recorded.get("file_evidence") != Some(&serde_json::to_value(&evidence)?) {
            continue;
        }
        let database = journal.database().lock().await;
        // Recheck the effect identity after filesystem verification.
        let current: bool = database.connection().query_row(
            "SELECT EXISTS(SELECT 1 FROM agent_run_effects e WHERE e.task_id = ?1 AND e.run_id = ?2
             AND e.state = 'completed_failure' AND e.rowid =
             (SELECT MAX(n.rowid) FROM agent_run_effects n WHERE n.task_id = ?1))",
            rusqlite::params![task_id, run_id],
            |row| row.get(0),
        )?;
        if !current {
            continue;
        }
        let terminal: bool = database.connection().query_row(
            "SELECT EXISTS(SELECT 1 FROM events WHERE task_id = ?1
              AND event_type IN ('task.completed','task.failed','task.stopped','task.cancelled')
              AND sequence_id > (SELECT MAX(sequence_id) FROM events
                 WHERE task_id = ?1 AND event_type = 'task.file_recovery.envelope'))",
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
        pending.push((envelope, objective, evidence));
    }
    Ok(pending)
}

pub(crate) async fn claimed_mutation_matches(
    journal: &crate::EventJournal,
    task_id: &str,
    workspace: &Path,
    objective: &str,
    binding: Option<&crate::core_protocol::SessionBinding>,
    conversation: Option<&crate::core_protocol::ConversationTaskContext>,
    goal_id: Option<&str>,
) -> Result<Option<Vec<(String, String)>>, evohime_local_storage::StorageError> {
    let workspace = workspace.canonicalize().ok();
    let pending = pending_mutation_resumes(journal, false).await?;
    let database = journal.database().lock().await;
    for (envelope, original, evidence) in pending {
        if envelope.task_id == task_id
            && workspace.as_ref() == Some(&envelope.workspace)
            && original.trim() == objective.trim()
            && binding == Some(&envelope.binding)
            && envelope.conversation.as_ref().map(|c| &c.context) == conversation
            && crate::task_resume::goal_binding_matches(
                &database,
                task_id,
                envelope.goal_id.as_deref(),
                goal_id,
            )?
        {
            return Ok(Some(evidence));
        }
    }
    Ok(None)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_matching_file_revisions_and_known_tools_can_resume() {
        let root =
            std::env::temp_dir().join(format!("evohime-file-recovery-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&root).expect("create workspace");
        std::fs::write(root.join("a.txt"), b"after").expect("write file");
        let task = uuid::Uuid::new_v4();
        let intents = vec![
            ToolIntent {
                call_id: "read-1".into(),
                tool: "read".into(),
            },
            ToolIntent {
                call_id: "edit-1".into(),
                tool: "edit".into(),
            },
        ];
        let proofs = vec![FileProof {
            call_id: "edit-1".into(),
            tool: "edit".into(),
            path: "a.txt".into(),
            before: crate::sha256_hex(b"before"),
            after: crate::sha256_hex(b"after"),
            operation_hash: "test".into(),
        }];
        assert_eq!(
            reconcile_files(&intents, &proofs, &root, task),
            Some(vec![("a.txt".into(), "applied".into())])
        );
        std::fs::write(root.join("a.txt"), b"before").expect("restore file");
        assert_eq!(
            reconcile_files(&intents, &proofs, &root, task),
            Some(vec![("a.txt".into(), "not_applied".into())])
        );
        std::fs::write(root.join("a.txt"), b"concurrent").expect("change file");
        assert!(reconcile_files(&intents, &proofs, &root, task).is_none());
        std::fs::write(root.join("a.txt"), b"after").expect("restore result");
        let mut unknown = intents.clone();
        unknown.push(ToolIntent {
            call_id: "push-1".into(),
            tool: "git_push".into(),
        });
        assert!(reconcile_files(&unknown, &proofs, &root, task).is_none());
        assert!(reconcile_files(&intents, &[], &root, task).is_none());
        let _ = std::fs::remove_dir_all(root);
    }
    #[tokio::test]
    async fn interrupted_edit_is_reconciled_before_a_single_resume_claim() {
        let root =
            std::env::temp_dir().join(format!("evohime-edit-resume-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&root).expect("create workspace");
        std::fs::write(root.join("a.txt"), b"a").expect("write initial file");
        let task = uuid::Uuid::new_v4();
        let task_id = task.to_string();
        let journal = crate::EventJournal::open(root.join("journal.db")).expect("open journal");
        let binding = crate::core_protocol::SessionBinding {
            permission_mode: Some(evohime_permissions::PermissionMode::Ask),
            ..Default::default()
        };
        let workspace_path = root.join(".");
        let envelope =
            MutationEnvelope::new("run-1", &task_id, &workspace_path, "Update a.txt", &binding)
                .expect("envelope");
        crate::task_checkpoint::TaskCheckpointRuntime::new(journal.clone())
            .capture_started(&task_id, &workspace_path, "Update a.txt")
            .await
            .expect("checkpoint");
        journal
            .record_audit(
                &task_id,
                "task.file_recovery.envelope",
                &serde_json::to_vec(&envelope).expect("serialize"),
            )
            .await
            .expect("envelope persisted");
        journal
            .begin_agent_run("run-1", &task_id, "intent")
            .await
            .expect("begin");
        record_intent_if_tracked(&journal, &task_id, "edit-1", "edit")
            .await
            .expect("intent");
        let context = evohime_tool_runtime::ToolContext {
            workspace_root: root.clone(),
            task_id: task,
            session_id: None,
            progress_tx: None,
            eva_workspace_root: None,
            self_development_profile: None,
            agent_depth: 0,
            self_development_test_gate: Default::default(),
        };
        record_file_proof(
            &journal,
            &context,
            "edit-1",
            "edit",
            &serde_json::json!({
                "path": "a.txt", "old_text": "a", "new_text": "ab",
                "expected_hash": crate::sha256_hex(b"a"),
            }),
        )
        .await
        .expect("proof");
        std::fs::write(root.join("a.txt"), b"ab").expect("simulate applied edit");
        journal
            .recover_and_reconcile_after_restart()
            .await
            .expect("reconcile");
        {
            let pending = pending_mutation_resumes(&journal, true)
                .await
                .expect("claim");
            assert_eq!(pending.len(), 1);
            assert_eq!(pending[0].2, vec![("a.txt".into(), "applied".into())]);
            assert!(claimed_mutation_matches(
                &journal,
                &task_id,
                &root,
                "Update a.txt",
                Some(&binding),
                None,
                None,
            )
            .await
            .expect("check binding")
            .is_some());
        }
        assert!(
            record_file_proof(
                &journal,
                &context,
                "edit-2",
                "edit",
                &serde_json::json!({
                    "path": "workspace/a.txt", "old_text": "a", "new_text": "ab",
                    "expected_hash": crate::sha256_hex(b"ab"),
                })
            )
            .await
            .is_err(),
            "an already applied edit must not run twice"
        );
        std::fs::write(root.join("a.txt"), b"concurrent").expect("change file");
        {
            assert!(pending_mutation_resumes(&journal, false)
                .await
                .expect("recheck")
                .is_empty());
        }
        drop(journal);
        let _ = std::fs::remove_dir_all(root);
    }
}
