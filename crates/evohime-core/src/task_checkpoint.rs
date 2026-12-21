//! Core-facing TaskCheckpoint contract (plan 23.1).
//!
//! The durable contract lives next to its SQLite representation so storage
//! can validate records independently. Core re-exports it as the public
//! authority boundary used by later runtime and IPC stages.

#[allow(ambiguous_glob_imports, unused_imports)]
pub use evohime_local_storage::domains::runs::{
    ApprovalState, CheckpointDecision, CheckpointItem, CheckpointRef, CheckpointSensitivity,
    CheckpointStatus, FileChange, FileChangeKind, FileReadRef, GateEvidence, GateStatus,
    InsertOutcome, PendingApproval, Provenance, TaskCheckpointError, TaskCheckpointStore,
    TaskCheckpointV1, TestEvidence, TestStatus, TASK_CHECKPOINT_MAX_BYTES,
    TASK_CHECKPOINT_MAX_ITEMS, TASK_CHECKPOINT_MAX_REFS, TASK_CHECKPOINT_VERSION,
};

use std::path::Path;

use evohime_context_budget::ledger::ContextLedgerEntry;
use serde::Serialize;

/// Immutable policy identity captured in every runtime checkpoint. A later
/// stage may add richer policy snapshots, but it must keep this reference
/// stable so recovery never silently resumes under an unknown contract.
pub const TASK_CHECKPOINT_POLICY_ID: &str = "task-checkpoint-policy-v1";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CheckpointCaptureReason {
    RunStarted,
    BeforeCompaction,
    ContextProjected,
    Completed,
    Failed,
    Paused,
    RecoveryBlocked,
}

impl CheckpointCaptureReason {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::RunStarted => "run_started",
            Self::BeforeCompaction => "before_compaction",
            Self::ContextProjected => "context_projected",
            Self::Completed => "completed",
            Self::Failed => "failed",
            Self::Paused => "paused",
            Self::RecoveryBlocked => "recovery_blocked",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum RecoveryDisposition {
    NoCheckpoint,
    Replayable,
    Terminal,
    Blocked,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ReplayedCheckpointEvent {
    pub sequence_id: i64,
    pub event_type: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct TaskCheckpointRecovery {
    pub disposition: RecoveryDisposition,
    pub checkpoint: Option<TaskCheckpointV1>,
    pub replayed_events: Vec<ReplayedCheckpointEvent>,
    pub warning: Option<String>,
}

#[derive(Clone)]
pub struct TaskCheckpointRuntime {
    journal: crate::EventJournal,
}

#[derive(Default)]
struct CheckpointCaptureDetails<'a> {
    kernel: Option<(
        &'a crate::analysis_kernel::AnalysisKernelSessionV1,
        &'a [crate::analysis_kernel::KernelObjectRefV1],
    )>,
    objective: Option<&'a str>,
    observed_revisions: Option<&'a std::collections::HashMap<String, String>>,
}

impl TaskCheckpointRuntime {
    pub fn new(journal: crate::EventJournal) -> Self {
        Self { journal }
    }

    /// Captures a bounded Core-owned projection. The model never supplies the
    /// authority fields: policy and contract refs, sequence, status and
    /// storage identity are all derived here immediately before persistence.
    pub async fn capture(
        &self,
        task_id: &str,
        workspace_root: &Path,
        status: CheckpointStatus,
        reason: CheckpointCaptureReason,
        ledger: Option<&ContextLedgerEntry>,
    ) -> Result<TaskCheckpointV1, evohime_local_storage::StorageError> {
        self.capture_inner(
            task_id,
            workspace_root,
            status,
            reason,
            ledger,
            CheckpointCaptureDetails::default(),
        )
        .await
    }

    /// Captures the original task objective when a run starts.
    pub async fn capture_started(
        &self,
        task_id: &str,
        workspace_root: &Path,
        objective: &str,
    ) -> Result<TaskCheckpointV1, evohime_local_storage::StorageError> {
        self.capture_inner(
            task_id,
            workspace_root,
            CheckpointStatus::InProgress,
            CheckpointCaptureReason::RunStarted,
            None,
            CheckpointCaptureDetails {
                objective: Some(objective),
                ..Default::default()
            },
        )
        .await
    }

    /// Captures the task objective and observed workspace revisions before context reduction.
    pub(crate) async fn capture_before_compaction(
        &self,
        task_id: &str,
        workspace_root: &Path,
        observed_revisions: &std::collections::HashMap<String, String>,
    ) -> Result<TaskCheckpointV1, evohime_local_storage::StorageError> {
        self.capture_inner(
            task_id,
            workspace_root,
            CheckpointStatus::InProgress,
            CheckpointCaptureReason::BeforeCompaction,
            None,
            CheckpointCaptureDetails {
                observed_revisions: Some(observed_revisions),
                ..Default::default()
            },
        )
        .await
    }

    /// Captures a checkpoint with explicitly selected, immutable analysis
    /// kernel refs. Values remain in the kernel/ArtifactStore; the checkpoint
    /// receives only the bounded metadata references.
    pub async fn capture_with_analysis_kernel(
        &self,
        input: AnalysisKernelCheckpointInput<'_>,
    ) -> Result<TaskCheckpointV1, evohime_local_storage::StorageError> {
        self.capture_inner(
            input.task_id,
            input.workspace_root,
            input.status,
            input.reason,
            input.ledger,
            CheckpointCaptureDetails {
                kernel: Some((input.session, input.objects)),
                ..Default::default()
            },
        )
        .await
    }

    async fn capture_inner(
        &self,
        task_id: &str,
        workspace_root: &Path,
        status: CheckpointStatus,
        reason: CheckpointCaptureReason,
        ledger: Option<&ContextLedgerEntry>,
        details: CheckpointCaptureDetails<'_>,
    ) -> Result<TaskCheckpointV1, evohime_local_storage::StorageError> {
        let workspace_id = crate::task_memory::workspace_scope_id(workspace_root);
        let checkpoint = {
            let database = self.journal.database().lock().await;
            let store = TaskCheckpointStore::new(database.connection());
            let parent = store.latest_valid_for_chat(&workspace_id, task_id)?;
            let latest_event_sequence = database.latest_event_sequence()?;
            let source_event_seq = parent
                .as_ref()
                .map(|parent| parent.source_event_seq.saturating_add(1))
                .unwrap_or_default()
                .max(latest_event_sequence);
            let mut checkpoint = build_checkpoint(
                task_id,
                &workspace_id,
                source_event_seq,
                parent.as_ref().map(|parent| parent.id.clone()),
                status,
                reason,
                ledger,
            )?;
            if status == CheckpointStatus::InProgress {
                if let Some(parent) = parent.as_ref() {
                    checkpoint.files_read = parent.files_read.clone();
                }
                if let Some(revisions) = details.observed_revisions {
                    checkpoint.files_read = workspace_read_refs(revisions);
                }
            }
            // Preserve the original objective across compaction and later captures.
            // The checkpoint contract rejects sensitive text. Keep the safe
            // placeholder if the supplied objective cannot be stored.
            let candidate = details
                .objective
                .map(|text| text.trim().chars().take(4_096).collect::<String>())
                .filter(|text| !text.is_empty())
                .or_else(|| {
                    parent
                        .as_ref()
                        .map(|checkpoint| checkpoint.objective.clone())
                });
            if let Some(candidate) = candidate {
                let fallback = checkpoint.clone();
                checkpoint.objective = candidate;
                checkpoint = match checkpoint.seal() {
                    Ok(checkpoint) => checkpoint,
                    Err(TaskCheckpointError::SensitiveText { .. }) => fallback,
                    Err(error) => return Err(error.into()),
                };
            }
            match details.kernel {
                Some((session, objects)) => {
                    crate::analysis_kernel::attach_checkpoint_refs(checkpoint, session, objects)
                        .map_err(evohime_local_storage::StorageError::TaskCheckpoint)
                }
                None => checkpoint
                    .seal()
                    .map_err(evohime_local_storage::StorageError::TaskCheckpoint),
            }?
        };

        let payload = serde_json::to_vec(&serde_json::json!({
            "checkpoint_id": checkpoint.id,
            "content_hash": checkpoint.content_hash,
            "reason": reason.as_str(),
            "source_event_seq": checkpoint.source_event_seq,
            "status": checkpoint.status,
        }))?;
        let database = self.journal.database().lock().await;
        let store = TaskCheckpointStore::new(database.connection());
        store.insert(&checkpoint)?;
        database.append_event(task_id, "task.checkpoint.saved", &payload)?;
        Ok(checkpoint)
    }

    /// Replays only bounded event metadata after the latest valid checkpoint.
    /// Payloads stay in Core/storage; an incomplete or blocked replay is never
    /// treated as permission to retry an external effect.
    pub async fn recover(
        &self,
        task_id: &str,
        workspace_root: &Path,
    ) -> Result<TaskCheckpointRecovery, evohime_local_storage::StorageError> {
        const REPLAY_LIMIT: usize = 256;
        let workspace_id = crate::task_memory::workspace_scope_id(workspace_root);
        let (checkpoint, events) = {
            let database = self.journal.database().lock().await;
            let store = TaskCheckpointStore::new(database.connection());
            (
                store.latest_valid_for_chat(&workspace_id, task_id)?,
                database.read_task_events(task_id, REPLAY_LIMIT)?,
            )
        };
        let Some(checkpoint) = checkpoint else {
            return Ok(TaskCheckpointRecovery {
                disposition: RecoveryDisposition::NoCheckpoint,
                checkpoint: None,
                replayed_events: Vec::new(),
                warning: None,
            });
        };

        let replayed_events = events
            .iter()
            .filter(|event| event.sequence_id > checkpoint.source_event_seq)
            .map(|event| ReplayedCheckpointEvent {
                sequence_id: event.sequence_id,
                event_type: event.event_type.clone(),
            })
            .collect::<Vec<_>>();
        let replay_window_truncated = events.len() == REPLAY_LIMIT
            && events
                .first()
                .is_some_and(|event| event.sequence_id > checkpoint.source_event_seq);
        let unknown_outcome = replayed_events
            .iter()
            .any(|event| event.event_type == "run.recovery.blocked");
        let terminal = matches!(
            checkpoint.status,
            CheckpointStatus::Completed | CheckpointStatus::Failed
        );
        let blocked = replay_window_truncated
            || unknown_outcome
            || matches!(
                checkpoint.status,
                CheckpointStatus::Blocked | CheckpointStatus::Conflicted | CheckpointStatus::Stale
            );
        let warning = if replay_window_truncated {
            Some(
                "checkpoint replay window is truncated; explicit reconciliation is required".into(),
            )
        } else if unknown_outcome {
            Some("recovery contains an unknown external outcome; blind retry is forbidden".into())
        } else if terminal {
            Some("checkpoint is terminal; start a new task identity for new work".into())
        } else {
            None
        };
        Ok(TaskCheckpointRecovery {
            disposition: if blocked {
                RecoveryDisposition::Blocked
            } else if terminal {
                RecoveryDisposition::Terminal
            } else {
                RecoveryDisposition::Replayable
            },
            checkpoint: Some(checkpoint),
            replayed_events,
            warning,
        })
    }
}

/// Параметры checkpoint с явно выбранными analysis-kernel references.
pub struct AnalysisKernelCheckpointInput<'a> {
    pub task_id: &'a str,
    pub workspace_root: &'a Path,
    pub status: CheckpointStatus,
    pub reason: CheckpointCaptureReason,
    pub ledger: Option<&'a ContextLedgerEntry>,
    pub session: &'a crate::analysis_kernel::AnalysisKernelSessionV1,
    pub objects: &'a [crate::analysis_kernel::KernelObjectRefV1],
}

// Only workspace-relative, revision-bound reads belong in the durable projection.
pub(crate) fn workspace_read_refs(
    revisions: &std::collections::HashMap<String, String>,
) -> Vec<FileReadRef> {
    let mut refs: Vec<_> = revisions
        .iter()
        .filter_map(|(key, revision)| {
            let path = key.strip_prefix("workspace:")?;
            if path.is_empty()
                || path.starts_with('/')
                || path.contains(':')
                || path.split('/').any(|part| part == ".." || part.is_empty())
                || path.chars().count() > 512
                || revision.len() != 64
                || !revision.bytes().all(|byte| byte.is_ascii_hexdigit())
            {
                return None;
            }
            Some(FileReadRef::core(path, revision.as_str()))
        })
        .collect();
    refs.sort_by(|a, b| a.path.cmp(&b.path));
    refs.truncate(TASK_CHECKPOINT_MAX_ITEMS);
    refs
}

// Bounded prompt projection of Core-owned state. File names and plan text
// remain untrusted data and cannot authorize effects.
pub(crate) struct ContinuityInput<'a> {
    pub task_id: &'a str,
    pub objective: &'a str,
    pub plan: Option<&'a str>,
    pub files: &'a [FileReadRef],
    pub mutation_done: bool,
    pub verification_done: bool,
    pub commit_done: bool,
    pub next: &'a str,
}

pub(crate) fn continuity_projection(input: ContinuityInput<'_>) -> serde_json::Value {
    serde_json::json!({
        "task_id": input.task_id,
        "objective_and_criteria": input.objective.chars().take(4096).collect::<String>(),
        "selected_plan": input.plan.map(|plan| plan.chars().take(2048).collect::<String>()),
        "read_files": input.files.iter().take(32)
            .map(|r| serde_json::json!({"path":r.path,"sha256":r.evidence_ref})).collect::<Vec<_>>(),
        "mutation_done": input.mutation_done,
        "verification_done": input.verification_done,
        "commit_done": input.commit_done,
        "next_step": input.next
    })
}

fn build_checkpoint(
    task_id: &str,
    workspace_id: &str,
    source_event_seq: i64,
    parent_checkpoint_id: Option<String>,
    status: CheckpointStatus,
    reason: CheckpointCaptureReason,
    ledger: Option<&ContextLedgerEntry>,
) -> Result<TaskCheckpointV1, TaskCheckpointError> {
    let task_ref_hash = crate::sha256_hex(task_id.as_bytes());
    let policy_hash = crate::sha256_hex(TASK_CHECKPOINT_POLICY_ID.as_bytes());
    let mut workflow_refs = vec![
        CheckpointRef {
            id: format!("task-scope-{task_ref_hash}"),
            kind: "task_scope".into(),
            content_hash: Some(task_ref_hash.clone()),
            sensitivity: CheckpointSensitivity::Internal,
            provenance: Provenance::core("core:task-runtime"),
        },
        CheckpointRef {
            id: TASK_CHECKPOINT_POLICY_ID.into(),
            kind: "policy_snapshot".into(),
            content_hash: Some(policy_hash),
            sensitivity: CheckpointSensitivity::Public,
            provenance: Provenance::core("core:task-runtime"),
        },
    ];
    if let Some(ledger) = ledger {
        let ledger_ref_hash = crate::sha256_hex(ledger.id.as_bytes());
        workflow_refs.push(CheckpointRef {
            id: format!("context-ledger-{ledger_ref_hash}"),
            kind: "context_ledger".into(),
            content_hash: Some(ledger.context_ledger_hash.clone()),
            sensitivity: CheckpointSensitivity::Internal,
            provenance: Provenance::core("core:context-budget"),
        });
    }
    let is_completed = status == CheckpointStatus::Completed;
    let completed_items = is_completed
        .then(|| CheckpointItem::core("task completed", "core:task-runtime"))
        .into_iter()
        .collect();
    let blockers = matches!(
        status,
        CheckpointStatus::Blocked | CheckpointStatus::Conflicted | CheckpointStatus::Stale
    )
    .then(|| CheckpointItem::core(status_as_text(status), "core:recovery"))
    .into_iter()
    .collect();
    let remaining_items = (!is_completed)
        .then(|| CheckpointItem::model("continue from the durable checkpoint", "runtime:next"))
        .into_iter()
        .collect();
    let next_action = (!is_completed).then(|| {
        CheckpointItem::model(
            "replay durable state before the next effect",
            "runtime:next",
        )
    });
    let narrative_summary = Some(CheckpointItem::model(
        format!("checkpoint captured at {}", reason.as_str()),
        "runtime:checkpoint",
    ));
    TaskCheckpointV1 {
        id: format!("task-checkpoint-{}", uuid::Uuid::new_v4()),
        version: TASK_CHECKPOINT_VERSION,
        workspace_id: workspace_id.into(),
        chat_id: Some(if task_id.len() <= 128 {
            task_id.into()
        } else {
            format!("task-{task_ref_hash}")
        }),
        goal_id: None,
        parent_checkpoint_id,
        objective: "Task continuity checkpoint".into(),
        status,
        completed_items,
        remaining_items,
        decisions: vec![CheckpointDecision::core(
            "Core owns checkpoint authority and recovery",
            "core:task-runtime",
        )],
        blockers,
        files_read: Vec::new(),
        files_changed: Vec::new(),
        tests_passed: Vec::new(),
        tests_failed: Vec::new(),
        gates: Vec::new(),
        pending_approvals: Vec::new(),
        workflow_refs,
        child_refs: Vec::new(),
        artifact_refs: Vec::new(),
        open_questions: Vec::new(),
        next_action,
        narrative_summary,
        source_event_seq,
        created_at: crate::task_memory::now_millis() as i64,
        content_hash: String::new(),
    }
    .seal()
}

fn status_as_text(status: CheckpointStatus) -> String {
    match serde_json::to_string(&status) {
        Ok(value) => value.trim_matches('"').to_owned(),
        Err(error) => {
            tracing::warn!(%error, "checkpoint status serialization failed");
            "blocked".into()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn temporary_database_path(label: &str) -> PathBuf {
        std::env::temp_dir().join(format!(
            "evohime-task-checkpoint-{label}-{}.db",
            std::process::id()
        ))
    }

    #[test]
    fn continuity_keeps_plan_criteria_and_next_step() {
        let files = vec![FileReadRef::core("src/lib.rs", "a".repeat(64))];
        let value = continuity_projection(ContinuityInput {
            task_id: "task",
            objective: "Fix range",
            plan: Some("Verify Unicode"),
            files: &files,
            mutation_done: false,
            verification_done: false,
            commit_done: false,
            next: "Edit src/lib.rs",
        });
        assert_eq!(value["selected_plan"], "Verify Unicode");
        assert_eq!(value["read_files"][0]["path"], "src/lib.rs");
        assert_eq!(value["next_step"], "Edit src/lib.rs");
    }

    #[test]
    fn checkpoint_read_refs_exclude_other_namespaces_and_invalid_paths() {
        let hash = "a".repeat(64);
        let revisions = std::collections::HashMap::from([
            ("workspace:src/lib.rs".into(), hash.clone()),
            ("uploads:file".into(), hash.clone()),
            ("workspace:../secret".into(), hash.clone()),
            ("workspace:bad.rs".into(), "invalid".into()),
        ]);
        let refs = workspace_read_refs(&revisions);
        assert_eq!(refs.len(), 1);
        assert_eq!(refs[0].path, "src/lib.rs");
    }

    #[test]
    fn capture_reasons_are_stable_wire_values() {
        assert_eq!(
            CheckpointCaptureReason::BeforeCompaction.as_str(),
            "before_compaction"
        );
        assert_eq!(
            serde_json::to_string(&RecoveryDisposition::Replayable).unwrap(),
            "\"replayable\""
        );
    }

    #[test]
    fn runtime_builder_keeps_authority_in_core() {
        let checkpoint = build_checkpoint(
            "task-1",
            "workspace-1",
            7,
            None,
            CheckpointStatus::InProgress,
            CheckpointCaptureReason::RunStarted,
            None,
        )
        .expect("checkpoint builds");
        assert!(checkpoint
            .workflow_refs
            .iter()
            .all(|reference| matches!(reference.provenance, Provenance::CoreDerived { .. })));
        assert_eq!(checkpoint.validate(), Ok(()));
    }

    #[tokio::test]
    async fn runtime_capture_replays_only_bounded_event_metadata() {
        let path = temporary_database_path("replay");
        let _ = std::fs::remove_file(&path);
        let journal = crate::EventJournal::open(&path).expect("journal opens");
        let runtime = TaskCheckpointRuntime::new(journal.clone());
        let workspace = Path::new("C:/workspace/evohime");
        runtime
            .capture_started("task-1", workspace, "Implement the requested change")
            .await
            .expect("initial checkpoint persists");
        journal
            .database()
            .lock()
            .await
            .append_event("task-1", "tool.started", br#"{"raw":"secret"}"#)
            .expect("event persists");
        let latest = runtime
            .capture(
                "task-1",
                workspace,
                CheckpointStatus::InProgress,
                CheckpointCaptureReason::ContextProjected,
                None,
            )
            .await
            .expect("second checkpoint persists");
        assert_eq!(latest.objective, "Implement the requested change");
        journal
            .database()
            .lock()
            .await
            .append_event("task-1", "tool.started", br#"{"raw":"secret"}"#)
            .expect("post-checkpoint event persists");

        let recovery = runtime
            .recover("task-1", workspace)
            .await
            .expect("recovery reads");
        assert_eq!(recovery.disposition, RecoveryDisposition::Replayable);
        assert_eq!(recovery.checkpoint.as_ref().unwrap().id, latest.id);
        assert!(recovery
            .replayed_events
            .iter()
            .any(|event| event.event_type == "tool.started"));
        let serialized = serde_json::to_string(&recovery).unwrap();
        assert!(!serialized.contains("secret"));
        let _ = std::fs::remove_file(path);
    }

    #[tokio::test]
    async fn runtime_capture_persists_selected_analysis_kernel_refs() {
        let path = temporary_database_path("kernel-refs");
        let _ = std::fs::remove_file(&path);
        let journal = crate::EventJournal::open(&path).expect("journal opens");
        let runtime = TaskCheckpointRuntime::new(journal);
        let session = crate::analysis_kernel::AnalysisKernelSessionV1 {
            schema_version: 1,
            id: "kernel-1".into(),
            task_id: "task-kernel".into(),
            workspace_id: "workspace-kernel".into(),
            runtime_version: "trusted-local-1".into(),
            package_manifest_hash: "a".repeat(64),
            policy_hash: "b".repeat(64),
            status: crate::analysis_kernel::KernelStatus::Running,
            revision: 1,
            limits: crate::analysis_kernel::KernelLimitsV1::default(),
            created_at_ms: 1,
            updated_at_ms: 1,
        };
        let object = crate::analysis_kernel::KernelObjectRefV1 {
            id: "object-1".into(),
            kernel_id: session.id.clone(),
            logical_name: "rows".into(),
            type_hint: "json".into(),
            size: 2,
            sensitivity: crate::analysis_kernel::KernelSensitivity::Internal,
            persistence: crate::analysis_kernel::KernelObjectPersistence::Checkpointed,
            content_hash: Some("c".repeat(64)),
            artifact_locator: Some("artifact://kernel/object-1".into()),
            provenance: "core:analysis-kernel".into(),
            created_at_ms: 2,
            invalidated_at_ms: None,
        };
        let checkpoint = runtime
            .capture_with_analysis_kernel(AnalysisKernelCheckpointInput {
                task_id: "task-kernel",
                workspace_root: Path::new("C:/workspace/evohime"),
                status: CheckpointStatus::InProgress,
                reason: CheckpointCaptureReason::BeforeCompaction,
                ledger: None,
                session: &session,
                objects: &[object],
            })
            .await
            .expect("kernel refs persist through checkpoint capture");
        assert!(checkpoint
            .artifact_refs
            .iter()
            .any(|reference| reference.id == "object-1"));
        assert!(checkpoint.validate().is_ok());
        let _ = std::fs::remove_file(path);
    }

    #[tokio::test]
    async fn unknown_outcome_blocks_resume_and_corrupt_latest_falls_back() {
        let path = temporary_database_path("recovery");
        let _ = std::fs::remove_file(&path);
        let journal = crate::EventJournal::open(&path).expect("journal opens");
        let runtime = TaskCheckpointRuntime::new(journal.clone());
        let workspace = Path::new("C:/workspace/evohime");
        let first = runtime
            .capture(
                "task-2",
                workspace,
                CheckpointStatus::InProgress,
                CheckpointCaptureReason::RunStarted,
                None,
            )
            .await
            .expect("initial checkpoint persists");
        let second = runtime
            .capture(
                "task-2",
                workspace,
                CheckpointStatus::InProgress,
                CheckpointCaptureReason::BeforeCompaction,
                None,
            )
            .await
            .expect("latest checkpoint persists");
        journal
            .database()
            .lock()
            .await
            .connection()
            .execute(
                "UPDATE task_checkpoints SET canonical_json = ?1 WHERE id = ?2",
                rusqlite::params![b"{}", second.id],
            )
            .expect("corruption writes");
        let fallback = runtime
            .recover("task-2", workspace)
            .await
            .expect("corrupt latest falls back");
        assert_eq!(fallback.checkpoint.as_ref().unwrap().id, first.id);
        assert_eq!(fallback.disposition, RecoveryDisposition::Replayable);

        journal
            .database()
            .lock()
            .await
            .append_event("task-2", "run.recovery.blocked", br#"{"reason":"unknown"}"#)
            .expect("unknown outcome persists");
        let blocked = runtime
            .recover("task-2", workspace)
            .await
            .expect("blocked recovery reads");
        assert_eq!(blocked.disposition, RecoveryDisposition::Blocked);
        assert!(blocked
            .warning
            .as_deref()
            .unwrap_or_default()
            .contains("blind retry"));
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn runtime_builder_hashes_long_context_ledger_id_to_bounded_ref() {
        let long_task_id = format!(
            "eva-pulse-{}:role-ipc_security_auditor-{}:ledger-iteration-1234567890",
            uuid::Uuid::nil(),
            uuid::Uuid::nil()
        );
        let ledger = ContextLedgerEntry {
            id: long_task_id.clone(),
            schema_version: 1,
            task_id: long_task_id.clone(),
            session_id: "session-1".into(),
            model_call_id: "call-1".into(),
            created_at: 1,
            provider: "test".into(),
            model: "test-model".into(),
            profile_version: "v1".into(),
            profile_snapshot: "{}".into(),
            tokenizer_version: "v1".into(),
            normalizer_version: "v1".into(),
            strategy_version: "v1".into(),
            mandatory_tokens: 100,
            selected_optional_tokens: 0,
            reserves_tokens: 100,
            estimated_prompt_tokens: 100,
            selected_items: Vec::new(),
            dropped_items: Vec::new(),
            mandatory_parts: Vec::new(),
            ladder_levels_applied: Vec::new(),
            compression: Vec::new(),
            loadout: None,
            fallback_estimator: false,
            replan_of: None,
            outcome: evohime_context_budget::ledger::LedgerOutcome::Sent,
            budget_unavailable: None,
            context_ledger_hash: "a".repeat(64),
        };
        let checkpoint = build_checkpoint(
            &long_task_id,
            "workspace-1",
            9,
            None,
            CheckpointStatus::InProgress,
            CheckpointCaptureReason::RunStarted,
            Some(&ledger),
        )
        .expect("checkpoint builds even for long delegated ledger id");
        assert_eq!(checkpoint.validate(), Ok(()));
        assert!(checkpoint
            .workflow_refs
            .iter()
            .any(|reference| reference.kind == "context_ledger" && reference.id.len() <= 128));
    }
}
