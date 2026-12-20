//! Core runtime boundary for the chat-scoped Goal contract (plan 25.2).
//!
//! Storage owns validation and atomic persistence. Core is the only caller
//! that can create authoritative criteria evidence or change a Goal state.
//! Startup recovery is read-only and never retries an uncertain effect.

pub use evohime_local_storage::goal::{
    GoalCommand, GoalCriterionEvidence, GoalCriterionKind, GoalCriterionStatus, GoalCriterionV1,
    GoalError, GoalMutationResult, GoalProvenance, GoalRecoveryProjection, GoalStatus, GoalStore,
    GoalV1, GOAL_MAX_CRITERIA, GOAL_MAX_ID_CHARS, GOAL_MAX_READ_LIMIT, GOAL_MAX_TEXT_CHARS,
    GOAL_SCHEMA_VERSION,
};

use rusqlite::OptionalExtension;
use sha2::{Digest, Sha256};

/// Initial progress recorded by Core when an agent creates a goal.
pub(crate) const INITIAL_GOAL_PROGRESS: &str = "Цель создана. Критерии ожидают проверки.";

/// Core-authorized runtime operations for chat-scoped goals.
#[derive(Clone)]
pub struct GoalRuntime {
    journal: crate::EventJournal,
}

impl GoalRuntime {
    /// Creates a goal runtime over the event journal's database.
    pub fn new(journal: crate::EventJournal) -> Self {
        Self { journal }
    }

    /// Loads one goal by ID, returning `None` when it does not exist.
    pub async fn get(
        &self,
        goal_id: &str,
    ) -> Result<Option<GoalV1>, evohime_local_storage::StorageError> {
        let database = self.journal.database().lock().await;
        GoalStore::new(database.connection()).get(goal_id)
    }

    /// Lists goals in a workspace, bounded by the storage contract's read limit.
    pub async fn list(
        &self,
        workspace_id: &str,
        limit: usize,
    ) -> Result<Vec<GoalV1>, evohime_local_storage::StorageError> {
        let database = self.journal.database().lock().await;
        GoalStore::new(database.connection()).list(workspace_id, limit)
    }

    /// Lists goals belonging to one chat in a workspace.
    pub async fn list_for_chat(
        &self,
        workspace_id: &str,
        chat_id: &str,
        limit: usize,
    ) -> Result<Vec<GoalV1>, evohime_local_storage::StorageError> {
        let database = self.journal.database().lock().await;
        GoalStore::new(database.connection()).list_for_chat(workspace_id, chat_id, limit)
    }

    /// Returns recovery projections enriched with warnings from linked runs.
    ///
    /// This read-only operation does not retry interrupted workflows or children.
    pub async fn recovery(
        &self,
        workspace_id: &str,
    ) -> Result<Vec<GoalRecoveryProjection>, evohime_local_storage::StorageError> {
        let database = self.journal.database().lock().await;
        let store = GoalStore::new(database.connection());
        let mut projections = store.recovery(workspace_id)?;
        let goals = store.list(workspace_id, GOAL_MAX_READ_LIMIT)?;
        for projection in &mut projections {
            let Some(goal) = goals.iter().find(|goal| goal.id == projection.goal_id) else {
                continue;
            };
            let mut warnings = Vec::new();
            if !projection.warning.is_empty() {
                warnings.push(projection.warning.clone());
            }
            for reference_id in &goal.workflow_run_ids {
                if let Some(warning) = linked_workflow_warning(database.connection(), reference_id)?
                {
                    warnings.push(warning);
                }
            }
            for reference_id in &goal.child_run_ids {
                if let Some(warning) = linked_child_warning(database.connection(), reference_id)? {
                    warnings.push(warning);
                }
            }
            if let Some(reference_id) = &goal.checkpoint_id {
                if let Some(warning) =
                    linked_checkpoint_warning(database.connection(), reference_id)?
                {
                    warnings.push(warning);
                }
            }
            projection.warning = warnings
                .join(" ")
                .chars()
                .take(GOAL_MAX_TEXT_CHARS)
                .collect();
        }
        Ok(projections)
    }

    /// Creates a goal with the supplied Core-authored mutation command.
    pub async fn create(
        &self,
        goal: &GoalV1,
        command: GoalCommand<'_>,
    ) -> Result<GoalMutationResult, evohime_local_storage::StorageError> {
        let database = self.journal.database().lock().await;
        GoalStore::new(database.connection()).create(goal, command)
    }

    /// Transitions a goal using optimistic concurrency via `expected_version`.
    pub async fn transition(
        &self,
        goal_id: &str,
        expected_version: u64,
        status: GoalStatus,
        command: GoalCommand<'_>,
    ) -> Result<GoalMutationResult, evohime_local_storage::StorageError> {
        let database = self.journal.database().lock().await;
        GoalStore::new(database.connection()).transition(goal_id, expected_version, status, command)
    }

    /// Updates the objective or criteria if the expected version still matches.
    pub async fn update(
        &self,
        goal_id: &str,
        expected_version: u64,
        objective: Option<String>,
        criteria: Option<Vec<GoalCriterionV1>>,
        command: GoalCommand<'_>,
    ) -> Result<GoalMutationResult, evohime_local_storage::StorageError> {
        let database = self.journal.database().lock().await;
        GoalStore::new(database.connection()).update(
            goal_id,
            expected_version,
            objective,
            criteria,
            command,
        )
    }

    /// Applies criterion evidence and updates goal completion state atomically.
    pub async fn verify_criterion(
        &self,
        goal_id: &str,
        expected_version: u64,
        evidence: GoalCriterionEvidence<'_>,
        command: GoalCommand<'_>,
    ) -> Result<GoalMutationResult, evohime_local_storage::StorageError> {
        let database = self.journal.database().lock().await;
        GoalStore::new(database.connection()).verify_criterion(
            goal_id,
            expected_version,
            evidence,
            command,
        )
    }

    /// Links a goal to an existing workflow, child run, or checkpoint.
    ///
    /// Returns a reference-not-found error when the referenced durable record is
    /// absent; a client request alone cannot establish that the reference exists.
    pub async fn link_reference(
        &self,
        goal_id: &str,
        expected_version: u64,
        kind: &str,
        reference_id: &str,
        command: GoalCommand<'_>,
    ) -> Result<GoalMutationResult, evohime_local_storage::StorageError> {
        let database = self.journal.database().lock().await;
        if !reference_exists(database.connection(), kind, reference_id)? {
            return Err(evohime_local_storage::StorageError::Goal(
                GoalError::ReferenceNotFound {
                    kind: kind.to_owned(),
                    reference_id: reference_id.to_owned(),
                },
            ));
        }
        GoalStore::new(database.connection()).link_reference(
            goal_id,
            expected_version,
            kind,
            reference_id,
            command,
        )
    }

    /// Reconciles Hive goals with durable continuation runs on startup.
    /// Running continuations remain eligible for recovery. Goals without a
    /// recoverable run are blocked until their state can be established.
    pub async fn reconcile_hive_goals_on_startup(
        &self,
    ) -> Result<usize, evohime_local_storage::StorageError> {
        let database = self.journal.database().lock().await;
        let stale: Vec<(String, i64)> = {
            let mut statement = database.connection().prepare(
                "SELECT id, version FROM goals
                 WHERE chat_id = 'hive-system-chat' AND status = 'active'
                 ORDER BY created_at_ms ASC LIMIT 100",
            )?;
            let rows = statement.query_map([], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?))
            })?;
            rows.collect::<Result<Vec<_>, _>>()?
        };
        let store = GoalStore::new(database.connection());
        let mut changed = 0usize;
        for (goal_id, version_i64) in stale {
            let Ok(expected_version) = u64::try_from(version_i64) else {
                continue;
            };
            let running: bool = database.connection().query_row(
                "SELECT EXISTS(SELECT 1 FROM continuation_runs WHERE goal_id=?1 AND state='running')",
                [&goal_id],
                |row| row.get(0),
            )?;
            if running {
                continue;
            }
            let idempotency_key = format!("core-startup-block:{goal_id}:v{expected_version}");
            let digest = Sha256::digest(idempotency_key.as_bytes());
            let command_hash: String = digest.iter().map(|byte| format!("{byte:02x}")).collect();
            store.transition(
                &goal_id,
                expected_version,
                GoalStatus::Blocked,
                GoalCommand::new("core", &idempotency_key, &command_hash),
            )?;
            changed += 1;
        }
        Ok(changed)
    }
}

/// A client may request a link, but only Core can attest that the referenced
/// durable runtime object exists. Missing optional tables are treated as an
/// unavailable backend, never as an implicit successful link.
fn reference_exists(
    connection: &rusqlite::Connection,
    kind: &str,
    reference_id: &str,
) -> Result<bool, evohime_local_storage::StorageError> {
    let table_exists = |table: &str| -> Result<bool, rusqlite::Error> {
        Ok(connection
            .query_row(
                "SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = ?1",
                [table],
                |row| row.get::<_, i64>(0),
            )
            .optional()?
            .is_some())
    };
    let exists_in =
        |table: &str, column: &str| -> Result<bool, evohime_local_storage::StorageError> {
            if !table_exists(table)? {
                return Ok(false);
            }
            let query = format!("SELECT 1 FROM {table} WHERE {column} = ?1 LIMIT 1");
            Ok(connection
                .query_row(&query, [reference_id], |row| row.get::<_, i64>(0))
                .optional()?
                .is_some())
        };
    match kind {
        "workflow" => exists_in("workflow_runs", "run_id"),
        "child" => Ok(exists_in("child_task_requests", "child_task_id")?
            || exists_in("child_reports", "child_task_id")?
            || exists_in("coordinator_child_checkpoint", "child_task_id")?),
        "checkpoint" => exists_in("task_checkpoints", "id"),
        _ => Ok(false),
    }
}

fn linked_workflow_warning(
    connection: &rusqlite::Connection,
    reference_id: &str,
) -> Result<Option<String>, evohime_local_storage::StorageError> {
    if !reference_exists(connection, "workflow", reference_id)? {
        return Ok(Some(format!(
            "Workflow {reference_id} отсутствует; автоматическое продолжение запрещено."
        )));
    }
    let run_state: Option<String> = connection
        .query_row(
            "SELECT state FROM workflow_runs WHERE run_id = ?1",
            [reference_id],
            |row| row.get(0),
        )
        .optional()?;
    if run_state.as_deref() == Some("interrupted") {
        return Ok(Some(format!(
            "Workflow {reference_id} прерван; требуется reconciliation, blind retry запрещён."
        )));
    }
    let unknown_outcome: Option<String> = connection
        .query_row(
            "SELECT node_id FROM workflow_run_nodes
             WHERE run_id = ?1 AND state = 'unknown_outcome' LIMIT 1",
            [reference_id],
            |row| row.get(0),
        )
        .optional()?;
    Ok(unknown_outcome.map(|node_id| {
        format!(
            "Workflow {reference_id} содержит unknown outcome узла {node_id}; blind retry запрещён."
        )
    }))
}

fn linked_child_warning(
    connection: &rusqlite::Connection,
    reference_id: &str,
) -> Result<Option<String>, evohime_local_storage::StorageError> {
    if !reference_exists(connection, "child", reference_id)? {
        return Ok(Some(format!(
            "Child run {reference_id} отсутствует; автоматическое продолжение запрещено."
        )));
    }
    if !table_exists(connection, "coordinator_child_checkpoint")? {
        return Ok(None);
    }
    let checkpoint: Option<(String, i64)> = connection
        .query_row(
            "SELECT state, dead_letter FROM coordinator_child_checkpoint
             WHERE child_task_id = ?1 ORDER BY revision DESC LIMIT 1",
            [reference_id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?;
    Ok(checkpoint.and_then(|(state, dead_letter)| {
        (dead_letter != 0 || matches!(state.as_str(), "failed" | "timed_out"))
            .then(|| format!("Child run {reference_id} требует reconciliation: {state}."))
    }))
}

fn linked_checkpoint_warning(
    connection: &rusqlite::Connection,
    reference_id: &str,
) -> Result<Option<String>, evohime_local_storage::StorageError> {
    if !reference_exists(connection, "checkpoint", reference_id)? {
        return Ok(Some(format!(
            "Checkpoint {reference_id} отсутствует; автоматическое продолжение запрещено."
        )));
    }
    Ok(None)
}

fn table_exists(
    connection: &rusqlite::Connection,
    table: &str,
) -> Result<bool, evohime_local_storage::StorageError> {
    Ok(connection
        .query_row(
            "SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = ?1",
            [table],
            |row| row.get::<_, i64>(0),
        )
        .optional()?
        .is_some())
}

/// Stable workspace scope used by the Goal contract. The path itself remains
/// a shell concern and is never persisted in a Goal or sent in a projection.
/// Equivalent path spellings normalize to the same opaque identifier.
pub fn workspace_id_from_path(path: &str) -> String {
    let normalized = path.trim().replace('\\', "/").to_ascii_lowercase();
    hex::encode(Sha256::digest(normalized.as_bytes()))
}

/// Returns the current Unix timestamp in milliseconds, saturating at `i64::MAX`.
pub fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_millis().min(i64::MAX as u128) as i64)
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn goal_tool_and_storage_accept_the_same_criteria_count() {
        assert_eq!(
            evohime_tool_runtime::goal::MAX_SUCCESS_CRITERIA,
            GOAL_MAX_CRITERIA
        );
    }

    #[tokio::test]
    async fn agent_creation_summary_is_valid_and_replay_does_not_duplicate() {
        let directory = tempfile::tempdir().expect("tempdir");
        let journal =
            crate::EventJournal::open(directory.path().join("goals.db")).expect("journal");
        let runtime = GoalRuntime::new(journal);
        let now = now_ms();
        let goal = GoalV1 {
            id: "goal-retry".into(),
            version: 1,
            workspace_id: "ws-1".into(),
            chat_id: Some("chat-1".into()),
            objective: "Ship".into(),
            success_criteria: vec![GoalCriterionV1::new(
                "criterion-1",
                GoalCriterionKind::Manual,
                "Done",
            )],
            status: GoalStatus::Active,
            progress_summary: INITIAL_GOAL_PROGRESS.into(),
            completed_criteria: Vec::new(),
            remaining_criteria: Vec::new(),
            blockers: Vec::new(),
            next_action: None,
            workflow_run_ids: Vec::new(),
            child_run_ids: Vec::new(),
            checkpoint_id: None,
            token_budget: None,
            cost_budget_micros: None,
            continuation_budget: None,
            created_at_ms: now,
            updated_at_ms: now,
            created_by: "agent".into(),
            updated_by: "agent".into(),
            content_hash: String::new(),
        };
        let first = runtime
            .create(
                &goal,
                GoalCommand::new("agent", "create-retry", &"a".repeat(64)),
            )
            .await
            .expect("creates");
        let retry = runtime
            .create(
                &goal,
                GoalCommand::new("agent", "create-retry", &"a".repeat(64)),
            )
            .await
            .expect("replays");
        assert_eq!(first.goal.id, retry.goal.id);
        assert!(retry.deduplicated);
        assert_eq!(runtime.list("ws-1", 10).await.expect("list").len(), 1);
    }

    #[test]
    fn workspace_scope_is_stable_without_exposing_the_path() {
        let first = workspace_id_from_path(r"C:\Repo\EvoHime");
        assert_eq!(first, workspace_id_from_path("c:/repo/evohime"));
        assert_eq!(first.len(), 64);
        assert!(!first.contains("repo"));
    }

    #[tokio::test]
    async fn recovery_reports_missing_link_without_retrying_any_effect() {
        let directory = tempfile::tempdir().expect("temp dir");
        let journal = crate::EventJournal::open(directory.path().join("goal-recovery.db"))
            .expect("journal opens");
        let runtime = GoalRuntime::new(journal);
        let now = now_ms();
        let goal = GoalV1 {
            id: "goal-recovery".into(),
            version: 1,
            workspace_id: workspace_id_from_path("C:/workspace"),
            chat_id: None,
            objective: "Восстановить цель".into(),
            success_criteria: vec![GoalCriterionV1::new(
                "criterion-1",
                GoalCriterionKind::Manual,
                "Подтвердить результат",
            )],
            status: GoalStatus::Active,
            progress_summary: "Ожидает проверки".into(),
            completed_criteria: Vec::new(),
            remaining_criteria: Vec::new(),
            blockers: Vec::new(),
            next_action: Some("Проверить".into()),
            workflow_run_ids: Vec::new(),
            child_run_ids: Vec::new(),
            checkpoint_id: Some("missing-checkpoint".into()),
            token_budget: None,
            cost_budget_micros: None,
            continuation_budget: None,
            created_at_ms: now,
            updated_at_ms: now,
            created_by: "core".into(),
            updated_by: "core".into(),
            content_hash: String::new(),
        };
        runtime
            .create(
                &goal,
                GoalCommand::new("core", "goal-recovery-create", &"a".repeat(64)),
            )
            .await
            .expect("goal persists");

        let recovery = runtime
            .recovery(&goal.workspace_id)
            .await
            .expect("recovery reads");
        assert_eq!(recovery.len(), 1);
        assert!(recovery[0]
            .warning
            .contains("Checkpoint missing-checkpoint"));
        assert!(recovery[0].warning.contains("запрещено"));
    }

    #[tokio::test]
    async fn startup_blocks_only_hive_goals_without_running_continuations() {
        let directory = tempfile::tempdir().expect("tempdir");
        let journal =
            crate::EventJournal::open(directory.path().join("events.db")).expect("open journal");
        let runtime = GoalRuntime::new(journal);
        let now = 1_700_000_000_000i64;
        let make_goal = |id: &str, chat_id: &str| GoalV1 {
            id: id.into(),
            version: 1,
            workspace_id: "ws-1".into(),
            chat_id: Some(chat_id.into()),
            objective: "Test goal".into(),
            success_criteria: vec![GoalCriterionV1::new(
                "c-1",
                GoalCriterionKind::Artifact,
                "Done",
            )],
            status: GoalStatus::Active,
            progress_summary: "Active".into(),
            completed_criteria: Vec::new(),
            remaining_criteria: Vec::new(),
            blockers: Vec::new(),
            next_action: None,
            workflow_run_ids: Vec::new(),
            child_run_ids: Vec::new(),
            checkpoint_id: None,
            token_budget: None,
            cost_budget_micros: None,
            continuation_budget: None,
            created_at_ms: now,
            updated_at_ms: now,
            created_by: "core".into(),
            updated_by: "core".into(),
            content_hash: String::new(),
        };

        let hive_goal = make_goal("goal-hive-stale", "hive-system-chat");
        let user_goal = make_goal("goal-user-active", "user-chat-1");
        let running_goal = make_goal("goal-hive-running", "hive-system-chat");
        runtime
            .create(
                &running_goal,
                GoalCommand::new("core", "create-hive-running", &"c".repeat(64)),
            )
            .await
            .expect("create running hive goal");
        {
            let database = runtime.journal.database().lock().await;
            let connection = database.connection();
            connection.execute(
                "INSERT INTO continuation_policies (policy_id,revision,owner_scope,actor,enabled,canonical_json,content_hash,created_at_ms,updated_at_ms) VALUES ('policy',1,'scope','core',1,?1,'hash',1,1)",
                [b"{}".as_slice()],
            ).expect("create policy");
            connection.execute(
                "INSERT INTO continuation_runs (run_id,idempotency_key,task_id,owner_scope,policy_id,policy_revision,policy_hash,goal_id,state,max_continuations,max_model_turns,created_at_ms,updated_at_ms) VALUES ('run','key','task','scope','policy',1,'hash','goal-hive-running','running',2,8,1,1)",
                [],
            ).expect("create continuation");
        }
        runtime
            .create(
                &hive_goal,
                GoalCommand::new("core", "create-hive-stale", &"a".repeat(64)),
            )
            .await
            .expect("create hive goal");
        runtime
            .create(
                &user_goal,
                GoalCommand::new("core", "create-user-active", &"b".repeat(64)),
            )
            .await
            .expect("create user goal");

        let blocked = runtime
            .reconcile_hive_goals_on_startup()
            .await
            .expect("reconcile hive goals");
        assert_eq!(blocked, 1);
        assert_eq!(
            runtime
                .reconcile_hive_goals_on_startup()
                .await
                .expect("reconcile twice"),
            0
        );

        let hive_after = runtime
            .get("goal-hive-stale")
            .await
            .expect("get hive goal")
            .expect("hive goal exists");
        assert_eq!(hive_after.status, GoalStatus::Blocked);
        assert_eq!(
            runtime
                .get("goal-hive-running")
                .await
                .expect("get goal")
                .expect("goal exists")
                .status,
            GoalStatus::Active
        );

        let user_after = runtime
            .get("goal-user-active")
            .await
            .expect("get user goal")
            .expect("user goal exists");
        assert_eq!(user_after.status, GoalStatus::Active);
    }
}
