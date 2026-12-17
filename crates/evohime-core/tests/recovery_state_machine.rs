use evohime_core::EventJournal;
use evohime_local_storage::{
    LocalDatabase, RecoveryState, RunCheckpointRecord, RunEffectRecord, RunRecord, WorkItemRecord,
};
use std::{
    env,
    path::PathBuf,
    time::{SystemTime, UNIX_EPOCH},
};

fn temp_path(suffix: &str) -> PathBuf {
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("clock is valid")
        .as_nanos();
    env::temp_dir().join(format!(
        "evohime-recovery-state-machine-{suffix}-{stamp}.db"
    ))
}

fn seed_executing_effect(
    database: &LocalDatabase,
    run_id: &str,
    effect_id: &str,
    task_id: &str,
    kind: &str,
) {
    database
        .create_project("project-state-machine", "State machine wiring", ".", None)
        .expect("project creates");
    let task = WorkItemRecord {
        id: task_id.into(),
        project_id: "project-state-machine".into(),
        parent_id: None,
        title: "state machine wiring".into(),
        description: String::new(),
        source_ref: None,
        acceptance_criteria: String::new(),
        non_goals: String::new(),
        status: "in_progress".into(),
        priority: 0,
        estimate: None,
        complexity: None,
        attempt_count: 0,
        version: 1,
    };
    database.create_work_item(&task).expect("task creates");
    let run = RunRecord {
        id: run_id.into(),
        work_item_id: task.id.clone(),
        status: "running".into(),
        policy_snapshot: Vec::new(),
        role_snapshot: Vec::new(),
        skill_snapshot: Vec::new(),
        model_route_snapshot: Vec::new(),
    };
    let checkpoint = RunCheckpointRecord {
        run_id: run.id.clone(),
        checkpoint_id: format!("checkpoint-{effect_id}"),
        stage: "build".into(),
        node_id: "bounded-build".into(),
        attempt: 1,
        input_hash: "state-machine-intent".into(),
        state_json: br#"{"stage":"build"}"#.to_vec(),
        pending_effects_json: format!("[\"{effect_id}\"]").into_bytes(),
        committed_at: String::new(),
    };
    let effect = RunEffectRecord {
        effect_id: effect_id.into(),
        run_id: run.id.clone(),
        node_id: "bounded-build".into(),
        kind: kind.into(),
        idempotency_key: format!("{run_id}:bounded-build"),
        immutable_intent_hash: "state-machine-intent".into(),
        state: "prepared".into(),
        started_at: None,
        completed_at: None,
        result_hash: None,
    };
    if kind == "agent_task" {
        database
            .prepare_agent_run_effect(&effect, &task.id)
            .expect("agent effect prepares");
        database
            .mark_agent_effect_executing(&effect.effect_id)
            .expect("agent effect starts");
    } else {
        database
            .prepare_run_effect(&run, &checkpoint, &effect)
            .expect("effect prepares");
        database
            .mark_effect_executing(&effect.effect_id)
            .expect("effect starts");
    }
}

/// Core startup recovery (`recover_and_reconcile_after_restart`, invoked from
/// `main.rs` before the IPC bridge starts serving) must drive every
/// recovered run through the durable, idempotent recovery state machine
/// (`RECOVERING -> RECONCILING -> RESUMABLE|BLOCKED`) instead of only
/// touching `run_effects`/`run_reconciliations` ad hoc. This is the wiring
/// that connects the bounded state machine (evohime-local-storage) to the
/// live Core dispatch/startup path.
#[tokio::test]
async fn startup_recovery_drives_the_durable_recovery_state_machine_to_blocked() {
    let path = temp_path("blocked");
    {
        let database = LocalDatabase::open(&path).expect("database opens");
        seed_executing_effect(
            &database,
            "run-blocked",
            "effect-blocked",
            "task-blocked",
            "bounded_build",
        );
    }

    let journal = EventJournal::open(&path).expect("journal reopens");
    let reconciliations = journal
        .recover_and_reconcile_after_restart()
        .await
        .expect("recovery runs");
    assert_eq!(reconciliations.len(), 1);

    let database = LocalDatabase::open(&path).expect("database reopens for assertions");
    let recovery = database
        .latest_recovery("run-blocked")
        .expect("recovery reads")
        .expect("recovery record exists");
    // No snapshot was ever recorded for this run, so the outcome is
    // unconfirmed and the state machine must land on BLOCKED, not silently
    // resume.
    assert_eq!(recovery.state, RecoveryState::Blocked);

    // Re-running recovery after nothing new is `unknown` must not attempt a
    // blind retry or a second, conflicting transition.
    let empty = journal
        .recover_and_reconcile_after_restart()
        .await
        .expect("second recovery pass runs");
    assert!(empty.is_empty());

    let _ = std::fs::remove_file(&path);
    let _ = std::fs::remove_file(path.with_extension("db-wal"));
    let _ = std::fs::remove_file(path.with_extension("db-shm"));
}

#[tokio::test]
async fn agent_run_with_terminal_task_failed_reconciles_as_failed_without_blocking() {
    let path = temp_path("agent-failed");
    {
        let database = LocalDatabase::open(&path).expect("database opens");
        seed_executing_effect(
            &database,
            "run-agent-failed",
            "effect-agent-failed",
            "task-agent-failed",
            "agent_task",
        );
        database
            .append_event(
                "task-agent-failed",
                "task.failed",
                br#"{"error_code":"task_failed"}"#,
            )
            .expect("terminal event persists");
    }

    let journal = EventJournal::open(&path).expect("journal reopens");
    let reconciliations = journal
        .recover_and_reconcile_after_restart()
        .await
        .expect("agent recovery runs");
    assert_eq!(reconciliations.len(), 1);
    assert_eq!(reconciliations[0].verifier, "task_event_journal");
    assert_eq!(reconciliations[0].state, "reconciled_failed");

    let database = LocalDatabase::open(&path).expect("database reopens for assertions");
    assert_eq!(
        database
            .get_agent_run_effect("effect-agent-failed")
            .unwrap()
            .unwrap()
            .state,
        "completed_failure"
    );
    assert_eq!(
        database
            .latest_agent_recovery("run-agent-failed")
            .unwrap()
            .unwrap()
            .state,
        RecoveryState::Failed
    );
    let health = database
        .read_recovery_health()
        .expect("recovery health queries");
    assert_eq!(health.unknown_effects, 0);
    assert_eq!(health.resumable_runs, 0);

    let _ = std::fs::remove_file(&path);
    let _ = std::fs::remove_file(path.with_extension("db-wal"));
    let _ = std::fs::remove_file(path.with_extension("db-shm"));
}

#[tokio::test]
async fn stale_blocked_agent_run_with_terminal_failure_clears_on_recovery() {
    let path = temp_path("agent-stale-blocked");
    {
        let database = LocalDatabase::open(&path).expect("database opens");
        seed_executing_effect(
            &database,
            "run-agent-stale",
            "effect-agent-stale",
            "task-agent-stale",
            "agent_task",
        );
        database.recover_unknown_effects().expect("sweep runs");
        database
            .transition_agent_recovery(evohime_local_storage::RecoveryTransitionInput {
                run_id: "run-agent-stale",
                next: RecoveryState::Recovering,
                effect_id: "effect-agent-stale",
                idempotency_key: "run-agent-stale:recovering",
                verifier: "startup",
                evidence_json: br#"{"reason":"process_restart"}"#,
                decision: "recovery_started",
            })
            .expect("recovering transitions");
        database
            .transition_agent_recovery(evohime_local_storage::RecoveryTransitionInput {
                run_id: "run-agent-stale",
                next: RecoveryState::Reconciling,
                effect_id: "effect-agent-stale",
                idempotency_key: "run-agent-stale:reconciling",
                verifier: "task_event_journal",
                evidence_json: br#"{"reason":"verifying_outcome"}"#,
                decision: "verifier_started",
            })
            .expect("reconciling transitions");
        database
            .reconcile_agent_run_effect(
                "effect-agent-stale",
                false,
                "task_event_journal",
                br#"{"decision":"blocked"}"#,
            )
            .expect("blocked reconciliation persists");
        database
            .transition_agent_recovery(evohime_local_storage::RecoveryTransitionInput {
                run_id: "run-agent-stale",
                next: RecoveryState::Blocked,
                effect_id: "effect-agent-stale",
                idempotency_key: "run-agent-stale:blocked",
                verifier: "task_event_journal",
                evidence_json: br#"{"decision":"blocked"}"#,
                decision: "blocked",
            })
            .expect("blocked state persists");
        database
            .append_event(
                "task-agent-stale",
                "task.failed",
                br#"{"error_code":"task_failed"}"#,
            )
            .expect("terminal failure persists");
    }

    let journal = EventJournal::open(&path).expect("journal reopens");
    journal
        .recover_and_reconcile_after_restart()
        .await
        .expect("recovery clears stale blocked run");

    let database = LocalDatabase::open(&path).expect("database reopens for assertions");
    assert_eq!(
        database
            .get_agent_run_effect("effect-agent-stale")
            .unwrap()
            .unwrap()
            .state,
        "completed_failure"
    );
    assert_eq!(
        database
            .latest_agent_recovery("run-agent-stale")
            .unwrap()
            .unwrap()
            .state,
        RecoveryState::Failed
    );
    let health = database
        .read_recovery_health()
        .expect("recovery health queries");
    assert_eq!(health.unknown_effects, 0);
    assert_eq!(health.resumable_runs, 0);

    let _ = std::fs::remove_file(&path);
    let _ = std::fs::remove_file(path.with_extension("db-wal"));
    let _ = std::fs::remove_file(path.with_extension("db-shm"));
}

#[tokio::test]
async fn agent_run_reconciles_only_from_a_durable_terminal_event() {
    let path = temp_path("agent-completed");
    {
        let database = LocalDatabase::open(&path).expect("database opens");
        seed_executing_effect(
            &database,
            "run-agent-completed",
            "effect-agent-completed",
            "task-agent-completed",
            "agent_task",
        );
        database
            .append_event(
                "task-agent-completed",
                "task.completed",
                br#"{"final_message":"done"}"#,
            )
            .expect("terminal event persists");
    }

    let journal = EventJournal::open(&path).expect("journal reopens");
    let reconciliations = journal
        .recover_and_reconcile_after_restart()
        .await
        .expect("agent recovery runs");
    assert_eq!(reconciliations.len(), 1);
    assert_eq!(reconciliations[0].verifier, "task_event_journal");
    assert_eq!(reconciliations[0].state, "reconciled_success");

    let database = LocalDatabase::open(&path).expect("database reopens for assertions");
    assert_eq!(
        database
            .get_agent_run_effect("effect-agent-completed")
            .unwrap()
            .unwrap()
            .state,
        "completed_success"
    );
    assert_eq!(
        database
            .latest_agent_recovery("run-agent-completed")
            .unwrap()
            .unwrap()
            .state,
        RecoveryState::Resumable
    );

    let _ = std::fs::remove_file(&path);
    let _ = std::fs::remove_file(path.with_extension("db-wal"));
    let _ = std::fs::remove_file(path.with_extension("db-shm"));
}

#[tokio::test]
async fn recovery_revisits_unknown_effect_after_interrupted_sweep() {
    let path = temp_path("interrupted-sweep");
    {
        let database = LocalDatabase::open(&path).unwrap();
        seed_executing_effect(
            &database,
            "run-swept",
            "effect-swept",
            "task-swept",
            "agent_task",
        );
        database.recover_unknown_effects().unwrap();
        assert!(database
            .task_has_unresolved_effect("task-swept", "another-run")
            .unwrap());
        database
            .append_event("task-swept", "task.completed", br#"{"run_id":"run-swept"}"#)
            .unwrap();
        for _ in 0..260 {
            database
                .append_event("task-swept", "task.progress", b"{}")
                .unwrap();
        }
    }
    let journal = EventJournal::open(&path).unwrap();
    let recovered = journal.recover_and_reconcile_after_restart().await.unwrap();
    assert_eq!(recovered.len(), 1);
    assert_eq!(recovered[0].state, "reconciled_success");
    assert!(journal
        .recover_and_reconcile_after_restart()
        .await
        .unwrap()
        .is_empty());
    let database = LocalDatabase::open(&path).unwrap();
    let health = database.read_recovery_health().unwrap();
    assert_eq!(health.unknown_effects, 0);
    assert_eq!(health.blocked_runs, 0);
    assert_eq!(health.resumable_runs, 0);
    assert!(!database
        .task_has_unresolved_effect("task-swept", "another-run")
        .unwrap());
    drop(database);
    drop(journal);
    let _ = std::fs::remove_file(path);
}

#[tokio::test]
async fn blocked_recovery_accepts_late_verified_success_without_replay() {
    let path = temp_path("late-success");
    {
        let database = LocalDatabase::open(&path).unwrap();
        seed_executing_effect(
            &database,
            "run-late",
            "effect-late",
            "task-late",
            "agent_task",
        );
    }
    let journal = EventJournal::open(&path).unwrap();
    journal.recover_and_reconcile_after_restart().await.unwrap();
    assert!(journal
        .begin_agent_run("another-run", "task-late", "new-intent")
        .await
        .is_err());
    {
        let database = LocalDatabase::open(&path).unwrap();
        let health = database.read_recovery_health().unwrap();
        assert_eq!(health.blocked_runs, 1);
        assert_eq!(health.resumable_runs, 0);
        database
            .append_event("task-late", "task.completed", br#"{"run_id":"wrong-run"}"#)
            .unwrap();
    }
    assert!(journal
        .recover_and_reconcile_after_restart()
        .await
        .unwrap()
        .is_empty());
    {
        let database = LocalDatabase::open(&path).unwrap();
        database
            .append_event("task-late", "task.completed", br#"{"run_id":"run-late"}"#)
            .unwrap();
    }
    let recovered = journal.recover_and_reconcile_after_restart().await.unwrap();
    assert_eq!(recovered.len(), 1);
    assert_eq!(recovered[0].state, "reconciled_success");
    let database = LocalDatabase::open(&path).unwrap();
    assert_eq!(
        database
            .get_agent_run_effect("effect-late")
            .unwrap()
            .unwrap()
            .state,
        "completed_success"
    );
    assert_eq!(database.read_recovery_health().unwrap().blocked_runs, 0);
    drop(database);
    drop(journal);
    let _ = std::fs::remove_file(path);
}

#[tokio::test]
async fn recovery_finishes_ledger_after_reconciliation_commit() {
    let path = temp_path("interrupted-ledger");
    {
        let database = LocalDatabase::open(&path).unwrap();
        seed_executing_effect(
            &database,
            "run-ledger",
            "effect-ledger",
            "task-ledger",
            "agent_task",
        );
        database.recover_unknown_effects().unwrap();
        for (next, key) in [
            (RecoveryState::Recovering, "start"),
            (RecoveryState::Reconciling, "check"),
        ] {
            database
                .transition_agent_recovery(evohime_local_storage::RecoveryTransitionInput {
                    run_id: "run-ledger",
                    next,
                    effect_id: "effect-ledger",
                    idempotency_key: key,
                    verifier: "task_event_journal",
                    evidence_json: b"{}",
                    decision: key,
                })
                .unwrap();
        }
        database
            .reconcile_agent_run_effect("effect-ledger", true, "task_event_journal", b"{}")
            .unwrap();
    }
    let journal = EventJournal::open(&path).unwrap();
    let recovered = journal.recover_and_reconcile_after_restart().await.unwrap();
    assert_eq!(recovered.len(), 1);
    assert_eq!(recovered[0].state, "reconciled_success");
    let database = LocalDatabase::open(&path).unwrap();
    assert_eq!(
        database
            .latest_agent_recovery("run-ledger")
            .unwrap()
            .unwrap()
            .state,
        RecoveryState::Resumable
    );
    drop(database);
    drop(journal);
    let _ = std::fs::remove_file(path);
}

#[tokio::test]
async fn workflow_recovery_tracks_each_effect_and_counts_one_blocked_run() {
    let path = temp_path("multiple-effects");
    {
        let database = LocalDatabase::open(&path).unwrap();
        seed_executing_effect(
            &database,
            "run-multi",
            "effect-a",
            "task-multi",
            "bounded_build",
        );
        database
            .connection()
            .execute(
                "INSERT INTO run_effects(effect_id, run_id, node_id, kind, idempotency_key,
                     immutable_intent_hash, state, started_at)
                 SELECT 'effect-b', run_id, node_id, kind, 'second-effect',
                     immutable_intent_hash, state, started_at
                 FROM run_effects WHERE effect_id = 'effect-a'",
                [],
            )
            .unwrap();
    }
    let journal = EventJournal::open(&path).unwrap();
    assert_eq!(
        journal
            .recover_and_reconcile_after_restart()
            .await
            .unwrap()
            .len(),
        2
    );
    let database = LocalDatabase::open(&path).unwrap();
    let health = database.read_recovery_health().unwrap();
    assert_eq!(health.unknown_effects, 2);
    assert_eq!(health.blocked_runs, 1);
    assert_eq!(health.resumable_runs, 0);
    for effect in ["effect-a", "effect-b"] {
        assert_eq!(
            database
                .latest_recovery_for_effect("run-multi", effect)
                .unwrap()
                .unwrap()
                .state,
            RecoveryState::Blocked
        );
    }
    assert!(journal
        .recover_and_reconcile_after_restart()
        .await
        .unwrap()
        .is_empty());
    drop(database);
    drop(journal);
    let _ = std::fs::remove_file(path);
}

#[tokio::test]
async fn malformed_terminal_binding_does_not_resolve_unknown_effect() {
    let path = temp_path("invalid-terminal-binding");
    {
        let database = LocalDatabase::open(&path).unwrap();
        seed_executing_effect(
            &database,
            "run-malformed",
            "effect-malformed",
            "task-malformed",
            "agent_task",
        );
        database
            .append_event(
                "task-malformed",
                "task.completed",
                br#"{"run_id":42}"#,
            )
            .unwrap();
    }
    let journal = EventJournal::open(&path).unwrap();
    let recovered = journal.recover_and_reconcile_after_restart().await.unwrap();
    assert_eq!(recovered.len(), 1);
    assert_eq!(recovered[0].state, "reconciled_blocked");
    drop(journal);
    let _ = std::fs::remove_file(path);
}
