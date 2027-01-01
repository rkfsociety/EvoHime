use super::*;

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;

use crate::hive_state::{
    HiveStateSnapshot, HIVE_OBSERVATION_OBSERVING, HIVE_OBSERVATION_WAITING_FOR_TASKS,
};
use evohime_hive_contract::control::{HiveObservationControlRequest, HiveObservationSnapshot};
use evohime_hive_contract::HiveJournalProvider as _;

#[cfg(windows)]
#[tokio::test]
async fn observation_daemon_reports_status_and_wakes_on_settings_change_via_ipc() {
    use tokio::net::windows::named_pipe::ServerOptions;

    let directory = tempfile::tempdir().expect("temp dir");
    let journal =
        EventJournal::open(directory.path().join("observation-ipc.db")).expect("journal opens");
    let (coordinator, _events) = TaskCoordinator::new_with_journal(16, None, journal.clone());
    let pipe_name = format!(
        r"\\.\pipe\evohime-hive-bridge-test-{}",
        uuid::Uuid::new_v4()
    );
    let server_pipe = pipe_name.clone();
    let notify_count = Arc::new(AtomicUsize::new(0));
    let notify_counter = Arc::clone(&notify_count);
    let (done_tx, done_rx) = tokio::sync::oneshot::channel::<()>();
    let mut next_server = ServerOptions::new()
        .first_pipe_instance(true)
        .create(&server_pipe)
        .expect("create test named pipe");
    let server_task = tokio::spawn(async move {
        let mut kept_servers = Vec::with_capacity(3);
        for idx in 0..3 {
            let mut server = next_server;
            server.connect().await.expect("accept client");
            if idx < 2 {
                next_server = ServerOptions::new()
                    .create(&server_pipe)
                    .expect("create next test named pipe");
            } else {
                next_server = ServerOptions::new()
                    .create(&server_pipe)
                    .expect("create trailing test named pipe");
            }
            let req_bytes = evohime_desktop_ipc::transport::read_frame(&mut server)
                .await
                .expect("read request");
            let req: HiveObservationControlRequest =
                serde_json::from_slice(&req_bytes).expect("decode request");
            let resp_bytes = match req {
                HiveObservationControlRequest::GetHiveStateSnapshot => {
                    let snap = HiveStateSnapshot {
                        observation_status: HIVE_OBSERVATION_WAITING_FOR_TASKS.to_owned(),
                        ..Default::default()
                    };
                    serde_json::to_vec(&snap).expect("encode hive state")
                }
                HiveObservationControlRequest::NotifySettingsChanged => {
                    notify_counter.fetch_add(1, Ordering::SeqCst);
                    serde_json::to_vec(&HiveObservationSnapshot {
                        schema_version: 1,
                        owner: "hive_observation".to_owned(),
                        status: HIVE_OBSERVATION_OBSERVING.to_owned(),
                        reason: String::new(),
                        enabled: true,
                        next_wake_at_ms: Some(12345),
                    })
                    .expect("encode snapshot")
                }
                _ => serde_json::to_vec(&HiveObservationSnapshot {
                    schema_version: 1,
                    owner: "hive_observation".to_owned(),
                    status: HIVE_OBSERVATION_WAITING_FOR_TASKS.to_owned(),
                    reason: "waiting_for_tasks".to_owned(),
                    enabled: true,
                    next_wake_at_ms: Some(12345),
                })
                .expect("encode snapshot"),
            };
            evohime_desktop_ipc::transport::write_frame(&mut server, &resp_bytes)
                .await
                .expect("write response");
            let _ = tokio::io::AsyncWriteExt::flush(&mut server).await;
            kept_servers.push(server);
        }
        let _ = done_rx.await;
        drop(kept_servers);
        drop(next_server);
    });

    tokio::time::sleep(Duration::from_millis(20)).await;
    let proxy =
        Arc::new(crate::external_pulse::ExternalHiveObservationProxy::with_endpoint(pipe_name));
    let bridge =
        IpcBridge::with_coordinator(journal, coordinator).with_external_observation_proxy(proxy);

    let (event_type, payload) = super::ambient::ambient_call(
        &bridge,
        generated::command_envelope::Command::HiveObservationStatus(
            generated::HiveObservationStatusCommand {
                schema_version: 1,
                request_id: "observation-status".into(),
            },
        ),
    )
    .await;
    assert_eq!(event_type, "hive.observation_status");
    assert_eq!(payload["owner"], "hive_observation");
    assert_eq!(payload["status"], HIVE_OBSERVATION_WAITING_FOR_TASKS);
    assert_eq!(payload["reason"], "waiting_for_tasks");
    assert_eq!(payload["rate_limits_source"], "model_aggregate_hint");
    assert_eq!(payload["enabled"], true);

    bridge
        .set_hive_setting("proactive_evolution_enabled", "true", "shell")
        .await
        .expect("setting saves");
    for _ in 0..50 {
        if notify_count.load(Ordering::SeqCst) >= 1 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(
        notify_count.load(Ordering::SeqCst) >= 1,
        "settings change must notify external hive daemon"
    );

    let snapshot = bridge.hive_state_snapshot().await.expect("Hive snapshot");
    assert!(
        snapshot.observation_status == HIVE_OBSERVATION_WAITING_FOR_TASKS
            || snapshot.observation_status == HIVE_OBSERVATION_OBSERVING
    );
    let _ = done_tx.send(());
    let _ = tokio::time::timeout(Duration::from_secs(2), server_task).await;
}

#[tokio::test]
async fn autonomy_drain_survives_stale_settings_and_legacy_restart_until_explicit_resume() {
    let directory = tempfile::tempdir().expect("temp dir");
    let journal = EventJournal::open(directory.path().join("autonomy-mode.db")).expect("journal");
    let bridge = IpcBridge::new(journal.clone());
    async fn control(bridge: &IpcBridge, value: &str, role: &str) -> serde_json::Value {
        let bytes = bridge
            .set_hive_setting("hive_autonomy_mode", value, role)
            .await
            .unwrap();
        serde_json::from_slice(&bytes).unwrap()
    }
    assert_eq!(control(&bridge, "drain", "shell").await["accepted"], false);
    assert_eq!(control(&bridge, "run", "listener").await["accepted"], false);
    assert_eq!(
        control(&bridge, "invalid", "shell").await["accepted"],
        false
    );
    assert_eq!(control(&bridge, "run", "shell").await["accepted"], true);
    let stale_running = journal.hive_settings().await.unwrap();
    assert!(stale_running.can_admit_autonomous_cycle());
    let drained = control(&bridge, "drain", "shell").await;
    assert_eq!(drained["accepted"], true);
    assert_eq!(drained["proactive_evolution_enabled"], true);
    assert_eq!(drained["autonomous_admission_paused"], true);
    let mut stale = stale_running.clone();
    stale.proactive_evolution_enabled = false;
    journal.save_hive_settings(&stale).await.unwrap();
    let persisted = journal.hive_settings().await.unwrap();
    assert!(persisted.proactive_evolution_enabled);
    assert!(persisted.autonomous_admission_paused);
    assert!(!persisted.can_admit_autonomous_cycle());

    // Daemon startup false and shell's legacy reconnect true cannot undo drain.
    for value in ["false", "true"] {
        bridge
            .set_hive_setting("proactive_evolution_enabled", value, "shell")
            .await
            .unwrap();
        let settings = journal.hive_settings().await.unwrap();
        assert_eq!(settings.proactive_evolution_enabled, value == "true");
        assert!(settings.autonomous_admission_paused);
        assert!(!settings.can_admit_autonomous_cycle());
    }
    let snapshot = bridge.hive_state_snapshot().await.unwrap();
    assert!(snapshot.proactive_evolution_enabled);
    assert!(snapshot.autonomous_admission_paused);
    assert_eq!(control(&bridge, "run", "shell").await["accepted"], true);
    assert!(journal
        .hive_settings()
        .await
        .unwrap()
        .can_admit_autonomous_cycle());

    assert_eq!(control(&bridge, "drain", "shell").await["accepted"], true);
    assert_eq!(control(&bridge, "stop", "shell").await["accepted"], true);
    journal.save_hive_settings(&stale_running).await.unwrap();
    let stopped = journal.hive_settings().await.unwrap();
    assert!(!stopped.proactive_evolution_enabled);
    assert!(!stopped.autonomous_admission_paused);
}

#[tokio::test]
async fn queued_autonomous_queen_is_stopped_at_core_admission_during_drain() {
    let directory = tempfile::tempdir().expect("temp dir");
    let journal = EventJournal::open(directory.path().join("autonomy-queue.db")).expect("journal");
    journal
        .save_hive_autonomy_mode(crate::hive_settings::HiveAutonomyMode::Run)
        .await
        .unwrap();
    journal
        .save_hive_autonomy_mode(crate::hive_settings::HiveAutonomyMode::Drain)
        .await
        .unwrap();
    let (coordinator, mut events) = TaskCoordinator::new_with_journal(8, None, journal.clone());
    let task_id = format!("eva-pulse-{}", uuid::Uuid::new_v4());
    coordinator
        .dispatch(crate::CoreCommand::StartTask {
            task_id: task_id.clone(),
            prompt: "must not run".into(),
            workspace_root: None,
            hive_project_root: None,
            hive_project_id: None,
            preferred_route_hint: Some("hive".into()),
            conversation: None,
            goal_id: None,
            session_binding: None,
        })
        .await
        .unwrap();
    let event = tokio::time::timeout(Duration::from_secs(2), events.recv())
        .await
        .unwrap()
        .unwrap();
    assert!(
        matches!(event, crate::CoreEvent::TaskStopped { task_id: stopped } if stopped == task_id)
    );
    let records = journal
        .replay_events_since_ms(0, &["hive.autonomous.admission_paused"], 10)
        .await
        .unwrap();
    assert_eq!(records.len(), 1);
    assert_eq!(records[0].task_id, task_id);
}

#[tokio::test]
async fn rejects_legacy_eva_workspace_setting_key_without_special_path() {
    let directory = tempfile::tempdir().expect("temp dir");
    let journal =
        EventJournal::open(directory.path().join("workspace-setting.db")).expect("journal opens");
    let (coordinator, _events) = TaskCoordinator::new_with_journal(8, None, journal.clone());
    let bridge = IpcBridge::with_coordinator(journal.clone(), coordinator);

    // The Hive has no special "Eva sources" path anymore: any checkout is
    // registered as an ordinary project, and the legacy setting key is gone.
    let rejected = bridge
        .set_hive_setting("eva_workspace_path", "C:\\some\\checkout", "shell")
        .await
        .expect("unknown key is reported to UI");
    let rejected: serde_json::Value = serde_json::from_slice(&rejected).expect("rejection payload");
    assert_eq!(rejected["accepted"], false);
    assert!(rejected["error_code"]
        .as_str()
        .is_some_and(|error| !error.is_empty()));
}

#[tokio::test]
async fn unavailable_registered_project_does_not_block_adding_or_removing_projects() {
    let data = tempfile::tempdir().expect("data directory");
    let journal = EventJournal::open(data.path().join("projects.db")).expect("journal opens");
    let bridge = IpcBridge::new(journal.clone());
    let old = tempfile::tempdir().expect("old project directory");
    let old_path = crate::hive_settings::canonicalize_project_path(&old.path().to_string_lossy());
    let saved = bridge
        .save_watched_repositories(&serde_json::json!([old_path.clone()]).to_string())
        .await
        .expect("register old project");
    let saved: serde_json::Value = serde_json::from_slice(&saved).expect("response");
    assert_eq!(saved["accepted"], true);
    let old_id = journal.hive_settings().await.expect("settings").projects[0]
        .project_id
        .clone();
    old.close().expect("remove temporary project directory");

    let new = tempfile::tempdir().expect("new project directory");
    let new_path = new.path().to_string_lossy().into_owned();
    let saved = bridge
        .save_watched_repositories(
            &serde_json::json!([old_path.clone(), new_path.clone()]).to_string(),
        )
        .await
        .expect("add project with unavailable registration");
    let saved: serde_json::Value = serde_json::from_slice(&saved).expect("response");
    assert_eq!(saved["accepted"], true);
    let settings = journal.hive_settings().await.expect("reload settings");
    assert_eq!(settings.projects.len(), 2);
    assert_eq!(settings.projects[0].project_id, old_id);

    let rejected = bridge
        .save_watched_repositories(
            &serde_json::json!([new_path.clone(), old_path, data.path().join("missing")])
                .to_string(),
        )
        .await
        .expect("reject a new missing project");
    let rejected: serde_json::Value = serde_json::from_slice(&rejected).expect("response");
    assert_eq!(rejected["accepted"], false);
    let removed = bridge
        .save_watched_repositories(&serde_json::json!([new_path]).to_string())
        .await
        .expect("remove unavailable project");
    let removed: serde_json::Value = serde_json::from_slice(&removed).expect("response");
    assert_eq!(removed["accepted"], true);
    assert_eq!(
        journal
            .hive_settings()
            .await
            .expect("reload")
            .projects
            .len(),
        1
    );
}

#[tokio::test]
async fn adds_plain_directory_as_project_without_git_and_saves_permissions() {
    let directory = tempfile::tempdir().expect("data directory");
    let journal =
        EventJournal::open(directory.path().join("plain-project.db")).expect("journal opens");
    let bridge = IpcBridge::new(journal.clone());
    let project = tempfile::tempdir().expect("plain project directory");
    let path = project.path().to_string_lossy().into_owned();
    let canonical_path = crate::hive_settings::canonicalize_project_path(&path);

    let saved = bridge
        .save_watched_repositories(&serde_json::json!([path.clone()]).to_string())
        .await
        .expect("plain project is accepted");
    let saved: serde_json::Value = serde_json::from_slice(&saved).expect("saved payload");
    assert_eq!(saved["accepted"], true);
    assert_eq!(
        saved["watched_repositories"],
        serde_json::json!([canonical_path.clone()])
    );

    let permissions = serde_json::json!({
        (path.clone()): { "read": true, "edit": false, "run_commands": false, "commit": false, "push": false }
    });
    let saved = bridge
        .save_project_permissions(&permissions.to_string())
        .await
        .expect("permissions for plain project save");
    let saved: serde_json::Value = serde_json::from_slice(&saved).expect("permission payload");
    assert_eq!(saved["accepted"], true);
    assert!(
        !journal
            .hive_settings()
            .await
            .expect("settings reload")
            .project_permissions[&path]
            .edit
    );
    let reloaded = journal.hive_settings().await.expect("settings reload");
    assert_eq!(reloaded.projects.len(), 1);
    assert!(reloaded.projects[0].permissions.read);
    let snapshot = bridge
        .hive_state_snapshot_with_options(false)
        .await
        .expect("Hive snapshot");
    assert_eq!(snapshot.watched_repositories.len(), 1);
    assert_eq!(snapshot.watched_repositories[0].path, canonical_path);
    assert_eq!(snapshot.projects.len(), 1);

    bridge
        .save_watched_repositories("[]")
        .await
        .expect("remove project");
    let removed = journal.hive_settings().await.expect("reload after removal");
    assert!(removed.projects.is_empty());
    assert!(removed.watched_repositories.is_empty());
    assert!(removed.project_permissions.is_empty());
}

#[tokio::test]
async fn hive_snapshot_preserves_saved_parallel_limit() {
    let directory = tempfile::tempdir().expect("data directory");
    let journal = EventJournal::open(directory.path().join("limits.db")).expect("journal opens");
    let bridge = IpcBridge::new(journal);
    bridge
        .set_hive_setting("max_parallel_subagents", "7", "shell")
        .await
        .expect("save agent limit");
    let snapshot = bridge
        .hive_state_snapshot_with_options(true)
        .await
        .expect("Hive snapshot");
    assert_eq!(snapshot.limits.max_parallel_subagents, 7);
}

#[tokio::test]
async fn project_parallel_override_requires_shell_and_exact_explicit_value() {
    let directory = tempfile::tempdir().unwrap();
    let journal = EventJournal::open(directory.path().join("project-limit.db")).unwrap();
    let mut settings = crate::hive_settings::HiveSettings {
        max_parallel_subagents: 4,
        ..Default::default()
    };
    let id = settings
        .register_project(
            &directory.path().to_string_lossy(),
            Some("project"),
            Default::default(),
        )
        .unwrap()
        .project_id
        .clone();
    journal.save_hive_settings(&settings).await.unwrap();
    let bridge = IpcBridge::new(journal.clone());
    let payload = serde_json::json!({"project_id": id, "max_parallel_subagents": 28}).to_string();
    let denied: serde_json::Value = serde_json::from_slice(
        &bridge
            .set_hive_setting("project_max_parallel_subagents", &payload, "hive_daemon")
            .await
            .unwrap(),
    )
    .unwrap();
    assert_eq!(denied["accepted"], false);
    for invalid in [
        serde_json::json!({"project_id": id}),
        serde_json::json!({"project_id": id, "max_parallel_subagents": 257}),
        serde_json::json!({"project_id": id, "max_parallel_subagents": -1}),
        serde_json::json!({"project_id": id, "max_parallel_subagents": "8"}),
        serde_json::json!({"project_id": "unknown", "max_parallel_subagents": 8}),
    ] {
        let response: serde_json::Value = serde_json::from_slice(
            &bridge
                .set_hive_setting(
                    "project_max_parallel_subagents",
                    &invalid.to_string(),
                    "shell",
                )
                .await
                .unwrap(),
        )
        .unwrap();
        assert_eq!(response["accepted"], false);
    }
    let accepted: serde_json::Value = serde_json::from_slice(
        &bridge
            .set_hive_setting("project_max_parallel_subagents", &payload, "shell")
            .await
            .unwrap(),
    )
    .unwrap();
    assert_eq!(accepted["accepted"], true);
    assert_eq!(accepted["project_id"], id);
    assert_eq!(accepted["max_parallel_subagents"], 28);
    let snapshot = bridge.hive_state_snapshot_with_options(true).await.unwrap();
    assert_eq!(snapshot.limits.max_parallel_subagents, 4);
    assert_eq!(snapshot.projects[0].max_parallel_subagents, Some(28));
    assert!(snapshot.projects[0].direct_batch_ceiling.is_some());
    let reset = serde_json::json!({"project_id": id, "max_parallel_subagents": null}).to_string();
    let response: serde_json::Value = serde_json::from_slice(
        &bridge
            .set_hive_setting("project_max_parallel_subagents", &reset, "shell")
            .await
            .unwrap(),
    )
    .unwrap();
    assert_eq!(response["accepted"], true);
    assert_eq!(
        journal
            .hive_settings()
            .await
            .unwrap()
            .project_parallel_ceiling(Some(&id)),
        4
    );
}

#[tokio::test]
async fn set_hive_setting_daily_budget_usd() {
    let directory = tempfile::tempdir().expect("temp dir");
    let journal =
        EventJournal::open(directory.path().join("hive-budget.db")).expect("journal opens");
    let bridge = IpcBridge::new(journal.clone());

    let saved = bridge
        .set_hive_setting("daily_budget_usd", "2.5", "shell")
        .await
        .expect("valid daily budget saves");
    let saved: serde_json::Value = serde_json::from_slice(&saved).expect("saved json");
    assert_eq!(saved["accepted"], true);
    assert_eq!(saved["daily_budget_usd"], 2.5);
    assert_eq!(
        journal
            .hive_settings()
            .await
            .expect("settings load")
            .daily_budget_usd,
        2.5
    );

    let rejected = bridge
        .set_hive_setting("daily_budget_usd", "10001", "shell")
        .await
        .expect("out-of-range budget returns rejection payload");
    let rejected: serde_json::Value = serde_json::from_slice(&rejected).expect("rejected json");
    assert_eq!(rejected["accepted"], false);
    assert_eq!(
        journal
            .hive_settings()
            .await
            .expect("settings remain unchanged")
            .daily_budget_usd,
        2.5
    );
}

#[tokio::test]
async fn hive_limits_are_saved_per_provider_and_model() {
    let directory = tempfile::tempdir().expect("temp dir");
    let journal =
        EventJournal::open(directory.path().join("hive-model-limits.db")).expect("journal opens");
    let bridge = IpcBridge::new(journal.clone());

    let saved_first = bridge
        .set_hive_setting(
            "hive_request_limits",
            &serde_json::json!({
                "primary_profile": "rout",
                "primary_model": "model-a",
                "fallback_profile": null,
                "fallback_model": null,
                "primary_model_provided": true,
                "fallback_model_provided": true,
                "hive_request_interval_ms": 484,
                "primary_limits": {"rpm": 28, "rph": 0, "rp4h": 0, "rpd": 0},
                "fallback_limits": {"rpm": 0, "rph": 0, "rp4h": 0, "rpd": 0},
                "primary_token_quota": 15000000,
                "fallback_token_quota": 0,
                "primary_quota_reset_utc_midnight": false,
                "fallback_quota_reset_utc_midnight": false
            })
            .to_string(),
            "shell",
        )
        .await
        .expect("save first model limits");
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&saved_first).expect("response")["accepted"],
        true
    );

    assert_eq!(
        journal
            .hive_settings()
            .await
            .expect("settings")
            .hive_request_interval_ms,
        484
    );
    let switched = bridge
        .set_hive_setting("hive_model", "model-b", "shell")
        .await
        .expect("switch model");
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&switched).expect("response")["accepted"],
        true
    );
    assert_eq!(
        journal
            .hive_settings()
            .await
            .expect("settings")
            .hive_provider_limits
            .rpm,
        0
    );

    // Switching a model retains the explicitly saved Hive-only minimum.
    assert_eq!(
        journal
            .hive_settings()
            .await
            .expect("settings")
            .hive_request_interval_ms,
        484
    );

    let saved_second = bridge
        .set_hive_setting(
            "hive_request_limits",
            &serde_json::json!({
                "primary_profile": "rout",
                "primary_model": "model-b",
                "fallback_profile": null,
                "fallback_model": null,
                "primary_model_provided": true,
                "fallback_model_provided": true,
                "primary_limits": {"rpm": 5, "rph": 0, "rp4h": 0, "rpd": 0},
                "fallback_limits": {"rpm": 0, "rph": 0, "rp4h": 0, "rpd": 0},
                "primary_token_quota": 2000000,
                "fallback_token_quota": 0,
                "primary_quota_reset_utc_midnight": false,
                "fallback_quota_reset_utc_midnight": false
            })
            .to_string(),
            "shell",
        )
        .await
        .expect("save second model limits");
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&saved_second).expect("response")["accepted"],
        true
    );

    bridge
        .set_hive_setting("hive_model", "model-a", "shell")
        .await
        .expect("restore first model");
    assert_eq!(
        journal
            .hive_settings()
            .await
            .expect("settings")
            .hive_provider_limits
            .rpm,
        28
    );
    bridge
        .set_hive_setting("hive_model", "model-b", "shell")
        .await
        .expect("restore second model");
    let settings = journal.hive_settings().await.expect("settings");
    assert_eq!(settings.hive_provider_limits.rpm, 5);
    assert_eq!(settings.hive_daily_token_quota, 2_000_000);
    assert_eq!(
        settings.hive_provider_configs["rout"].model_settings["model-a"]
            .limits
            .rpm,
        28
    );
    assert_eq!(
        settings.hive_provider_configs["rout"].model_settings["model-b"]
            .limits
            .rpm,
        5
    );

    bridge
        .set_hive_setting("hive_fallback_provider_profile", "deepseek", "shell")
        .await
        .expect("select fallback provider");
    bridge
        .set_hive_setting("hive_fallback_model", "shared-model", "shell")
        .await
        .expect("select fallback model");
    let saved_fallback = bridge
        .set_hive_setting(
            "hive_request_limits",
            &serde_json::json!({
                "primary_profile": "rout",
                "primary_model": "model-b",
                "primary_model_provided": true,
                "fallback_profile": "deepseek",
                "fallback_model": "shared-model",
                "fallback_model_provided": true,
                "primary_limits": {"rpm": 5, "rph": 0, "rp4h": 0, "rpd": 0},
                "fallback_limits": {"rpm": 3, "rph": 0, "rp4h": 0, "rpd": 0},
                "primary_token_quota": 2_000_000,
                "fallback_token_quota": 1_000_000,
                "primary_quota_reset_utc_midnight": false,
                "fallback_quota_reset_utc_midnight": true
            })
            .to_string(),
            "shell",
        )
        .await
        .expect("save fallback model limits");
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&saved_fallback).expect("response")["accepted"],
        true
    );
    let settings = journal.hive_settings().await.expect("settings");
    assert_eq!(settings.hive_fallback_provider_limits.rpm, 3);
    assert_eq!(settings.hive_fallback_daily_token_quota, 1_000_000);
    assert_eq!(
        settings.hive_fallback_provider_configs["deepseek"].model_settings["shared-model"]
            .limits
            .rpm,
        3
    );

    bridge
        .set_hive_setting("hive_fallback_model", "shared-model-b", "shell")
        .await
        .expect("switch fallback model");
    assert_eq!(
        journal
            .hive_settings()
            .await
            .expect("settings")
            .hive_fallback_provider_limits
            .rpm,
        0
    );
    bridge
        .set_hive_setting("hive_fallback_model", "shared-model", "shell")
        .await
        .expect("restore fallback model");
    assert_eq!(
        journal
            .hive_settings()
            .await
            .expect("settings")
            .hive_fallback_provider_limits
            .rpm,
        3
    );

    let saved_provider_override = bridge
        .set_hive_setting(
            "hive_request_limits",
            &serde_json::json!({
                "primary_profile": "deepseek",
                "primary_model": "deepseek-chat",
                "primary_model_provided": true,
                "fallback_profile": "deepseek",
                "fallback_model": "shared-model",
                "fallback_model_provided": true,
                "primary_limits": {"rpm": 9, "rph": 0, "rp4h": 0, "rpd": 0},
                "fallback_limits": {"rpm": 3, "rph": 0, "rp4h": 0, "rpd": 0},
                "primary_token_quota": 400_000,
                "fallback_token_quota": 1_000_000,
                "primary_quota_reset_utc_midnight": false,
                "fallback_quota_reset_utc_midnight": true
            })
            .to_string(),
            "shell",
        )
        .await
        .expect("save limits for inactive provider");
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&saved_provider_override).expect("response")
            ["accepted"],
        true
    );
    let settings = journal.hive_settings().await.expect("settings");
    assert_eq!(settings.hive_provider_profile.as_deref(), Some("rout"));
    assert_eq!(settings.hive_provider_limits.rpm, 5);
    assert_eq!(
        settings.hive_provider_configs["deepseek"].model,
        Some("deepseek-chat".into())
    );
    assert_eq!(
        settings.hive_provider_configs["deepseek"].model_settings["deepseek-chat"]
            .limits
            .rpm,
        9
    );

    let legacy_directory = tempfile::tempdir().expect("legacy data directory");
    let legacy_journal = EventJournal::open(legacy_directory.path().join("legacy-hive-limits.db"))
        .expect("legacy journal opens");
    let legacy_settings = crate::hive_settings::HiveSettings {
        hive_provider_profile: Some("rout".into()),
        hive_model: Some("legacy-model".into()),
        hive_provider_limits: evohime_model_gateway::ProviderLimits {
            rpm: 13,
            ..evohime_model_gateway::ProviderLimits::default()
        },
        hive_daily_token_quota: 500,
        hive_provider_configs: std::collections::BTreeMap::from([(
            "rout".into(),
            crate::hive_settings::HiveProviderRouteSettings {
                model: Some("legacy-model".into()),
                limits: evohime_model_gateway::ProviderLimits {
                    rpm: 11,
                    ..evohime_model_gateway::ProviderLimits::default()
                },
                daily_token_quota: 400,
                ..crate::hive_settings::HiveProviderRouteSettings::default()
            },
        )]),
        ..crate::hive_settings::HiveSettings::default()
    };
    let mut legacy_payload = serde_json::to_value(legacy_settings).expect("legacy settings value");
    legacy_payload["schema_version"] = serde_json::json!(5);
    legacy_payload
        .as_object_mut()
        .expect("legacy settings object")
        .remove("hive_limit_settings_by_model");
    legacy_journal
        .save_hive_settings_payload(&legacy_payload.to_string())
        .await
        .expect("save schema-five legacy settings");
    let legacy_bridge = IpcBridge::new(legacy_journal.clone());
    let legacy_client_update = legacy_bridge
        .set_hive_setting(
            "hive_request_limits",
            &serde_json::json!({
                "primary_profile": "rout",
                "primary_limits": {"rpm": 7, "rph": 0, "rp4h": 0, "rpd": 0},
                "fallback_limits": {"rpm": 0, "rph": 0, "rp4h": 0, "rpd": 0},
                "primary_token_quota": 1_500_000,
                "fallback_token_quota": 0,
                "primary_quota_reset_utc_midnight": false,
                "fallback_quota_reset_utc_midnight": false
            })
            .to_string(),
            "shell",
        )
        .await
        .expect("save settings from an older client");
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&legacy_client_update).expect("response")
            ["accepted"],
        true
    );
    let settings = legacy_journal.hive_settings().await.expect("settings");
    assert_eq!(settings.hive_provider_profile.as_deref(), Some("rout"));
    assert_eq!(settings.hive_model.as_deref(), Some("legacy-model"));
    assert_eq!(settings.hive_provider_limits.rpm, 7);
    assert_eq!(settings.hive_daily_token_quota, 1_500_000);
    assert_eq!(
        settings.hive_provider_configs["rout"].model_settings["legacy-model"]
            .limits
            .rpm,
        7
    );
    assert_eq!(
        settings.hive_provider_configs["rout"].model_settings["legacy-model"].daily_token_quota,
        1_500_000
    );
}

#[tokio::test]
async fn project_permissions_require_a_registered_project_and_round_trip() {
    let directory = tempfile::tempdir().expect("data directory");
    let journal =
        EventJournal::open(directory.path().join("project-permissions.db")).expect("journal opens");
    let bridge = IpcBridge::new(journal.clone());
    let checkout = tempfile::tempdir().expect("project checkout");
    let init = std::process::Command::new("git")
        .args(["init", "--quiet"])
        .current_dir(checkout.path())
        .status()
        .expect("git init");
    assert!(init.success());
    let path = checkout.path().to_string_lossy().into_owned();
    let permissions = serde_json::json!({
        (path.clone()): { "read": true, "edit": true, "run_commands": false, "commit": false, "push": false }
    });
    let rejected = bridge
        .save_project_permissions(&permissions.to_string())
        .await
        .expect("unregistered project rejection is returned");
    let rejected: serde_json::Value = serde_json::from_slice(&rejected).expect("rejection json");
    assert_eq!(rejected["accepted"], false);
    let malformed = bridge
        .save_project_permissions(
            &serde_json::json!({
                (path.clone()): { "read": true, "unexpected": true }
            })
            .to_string(),
        )
        .await
        .expect("malformed permission rejection is returned");
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&malformed).expect("error payload")["accepted"],
        false
    );

    let mut settings = journal.hive_settings().await.expect("settings load");
    settings.watched_repositories.push(path.clone());
    journal
        .save_hive_settings(&settings)
        .await
        .expect("register project");
    let saved = bridge
        .save_project_permissions(&permissions.to_string())
        .await
        .expect("registered project permissions save");
    let saved: serde_json::Value = serde_json::from_slice(&saved).expect("saved json");
    assert_eq!(saved["accepted"], true);
    assert_eq!(
        journal
            .hive_settings()
            .await
            .expect("settings reload")
            .project_permissions[&path],
        crate::hive_settings::HiveProjectPermissions {
            read: true,
            edit: true,
            run_commands: false,
            commit: false,
            push: false,
            ..Default::default()
        }
    );
}

#[tokio::test]
async fn explicit_project_start_atomically_grants_only_its_pulse_and_resumes_it() {
    let dir = tempfile::tempdir().expect("tempdir");
    let first_path = dir.path().join("start-a");
    let second_path = dir.path().join("start-b");
    std::fs::create_dir_all(&first_path).expect("mkdir first");
    std::fs::create_dir_all(&second_path).expect("mkdir second");
    let journal = EventJournal::open(dir.path().join("project-start.db")).expect("journal opens");
    let bridge = IpcBridge::new(journal.clone());

    let register = |path: &std::path::Path, name: &str, request_id: &str| {
        generated::HiveProjectLifecycleCommand {
            schema_version: 1,
            request_id: request_id.into(),
            operation: "register".into(),
            project_id: String::new(),
            path: path.to_string_lossy().into_owned(),
            name: name.into(),
            permissions_json: serde_json::json!({
                "read": true,
                "edit": false,
                "run_commands": false,
                "commit": false,
                "push": false,
                "allow_self_tools": false,
                "allow_autonomous_pulse": false
            })
            .to_string(),
        }
    };
    let first: serde_json::Value = serde_json::from_slice(
        &bridge
            .hive_project_lifecycle(&register(&first_path, "First", "start-r1"))
            .await
            .expect("register first"),
    )
    .expect("first json");
    let second: serde_json::Value = serde_json::from_slice(
        &bridge
            .hive_project_lifecycle(&register(&second_path, "Second", "start-r2"))
            .await
            .expect("register second"),
    )
    .expect("second json");
    let first_id = first["project"]["project_id"].as_str().expect("first id");
    let second_id = second["project"]["project_id"].as_str().expect("second id");
    journal
        .set_hive_project_paused(first_id, true)
        .await
        .expect("pause first");
    journal
        .set_hive_project_paused(second_id, true)
        .await
        .expect("pause second");

    let started: serde_json::Value = serde_json::from_slice(
        &bridge
            .hive_project_lifecycle(&generated::HiveProjectLifecycleCommand {
                schema_version: 1,
                request_id: "start-r3".into(),
                operation: "start".into(),
                project_id: first_id.into(),
                path: String::new(),
                name: String::new(),
                permissions_json: String::new(),
            })
            .await
            .expect("start first"),
    )
    .expect("start json");
    assert_eq!(started["accepted"], true);
    assert_eq!(started["lifecycle_receipt"]["operation"], "start");
    assert_eq!(started["lifecycle_receipt"]["project_id"], first_id);
    assert_eq!(started["lifecycle_receipt"]["paused"], false);
    assert_eq!(started["lifecycle_receipt"]["allow_autonomous_pulse"], true);
    assert_eq!(
        started["lifecycle_receipt"]["settings_revision"],
        started["settings_revision"]
    );

    let settings = journal.hive_settings().await.expect("settings reload");
    let first_project = settings
        .projects()
        .iter()
        .find(|project| project.project_id == first_id)
        .expect("first project");
    let second_project = settings
        .projects()
        .iter()
        .find(|project| project.project_id == second_id)
        .expect("second project");
    assert!(first_project.permissions.allow_autonomous_pulse);
    assert!(first_project.permissions.read);
    assert!(!first_project.permissions.edit);
    assert!(!first_project.permissions.run_commands);
    assert!(!first_project.permissions.allow_self_tools);
    assert!(!first_project.permissions.commit);
    assert!(!first_project.permissions.push);
    assert!(!settings.is_project_paused(first_id));
    assert!(!second_project.permissions.allow_autonomous_pulse);
    assert!(settings.is_project_paused(second_id));
    assert!(!settings.proactive_evolution_enabled);
}

#[tokio::test]
async fn two_projects_snapshot_counters_isolation_and_removal_drain() {
    use evohime_hive_contract::HiveJournalProvider as _;

    let dir = tempfile::tempdir().expect("tempdir");
    let proj_a_dir = dir.path().join("proj-a");
    let proj_b_dir = dir.path().join("proj-b");
    std::fs::create_dir_all(&proj_a_dir).expect("mkdir a");
    std::fs::create_dir_all(&proj_b_dir).expect("mkdir b");

    let journal = EventJournal::open(dir.path().join("two-projects.db")).expect("journal opens");
    let bridge = IpcBridge::new(journal.clone());

    let reg_a = bridge
        .hive_project_lifecycle(&generated::HiveProjectLifecycleCommand {
            schema_version: 1,
            request_id: "r1".into(),
            operation: "register".into(),
            project_id: String::new(),
            path: proj_a_dir.to_string_lossy().into_owned(),
            name: "Alpha".into(),
            permissions_json: serde_json::json!({
                "read": true,
                "edit": true,
                "allow_self_tools": true,
                "allow_autonomous_pulse": true
            })
            .to_string(),
        })
        .await
        .expect("register A");
    let reg_a_json: serde_json::Value = serde_json::from_slice(&reg_a).expect("json A");
    assert_eq!(reg_a_json["accepted"], true);
    let id_a = reg_a_json["project"]["project_id"]
        .as_str()
        .expect("id A")
        .to_owned();

    let reg_b = bridge
        .hive_project_lifecycle(&generated::HiveProjectLifecycleCommand {
            schema_version: 1,
            request_id: "r2".into(),
            operation: "register".into(),
            project_id: String::new(),
            path: proj_b_dir.to_string_lossy().into_owned(),
            name: "Beta".into(),
            permissions_json: serde_json::json!({
                "read": true,
                "edit": false,
                "allow_self_tools": false,
                "allow_autonomous_pulse": false
            })
            .to_string(),
        })
        .await
        .expect("register B");
    let reg_b_json: serde_json::Value = serde_json::from_slice(&reg_b).expect("json B");
    assert_eq!(reg_b_json["accepted"], true);
    let id_b = reg_b_json["project"]["project_id"]
        .as_str()
        .expect("id B")
        .to_owned();

    // Project A has 1 running child; Project B has 1 failed child (attention_count=1).
    let child_a = serde_json::to_vec(&serde_json::json!({
        "child_task_id": "child-a-1",
        "parent_task_id": "task-a-1",
        "project_id": id_a,
        "role": "implementer",
        "display_name": "Агент А",
        "state": "running",
        "depth": 1
    }))
    .expect("payload A");
    journal
        .record_audit("task-a-1", "child.workflow", &child_a)
        .await
        .expect("audit A");

    let child_b = serde_json::to_vec(&serde_json::json!({
        "child_task_id": "child-b-1",
        "parent_task_id": "task-b-1",
        "project_id": id_b,
        "role": "researcher",
        "display_name": "Агент Б",
        "state": "failed",
        "depth": 1
    }))
    .expect("payload B");
    journal
        .record_audit("task-b-1", "child.workflow", &child_b)
        .await
        .expect("audit B");

    let snapshot = bridge
        .hive_state_snapshot_with_options(true)
        .await
        .expect("Hive snapshot");
    assert_eq!(snapshot.projects.len(), 2);
    let snap_a = snapshot
        .projects
        .iter()
        .find(|p| p.project_id == id_a)
        .expect("snap A");
    let snap_b = snapshot
        .projects
        .iter()
        .find(|p| p.project_id == id_b)
        .expect("snap B");
    assert_eq!(snap_a.active_agents_count, 1);
    assert_eq!(snap_a.attention_count, 0);
    assert_eq!(snap_a.queen.status, crate::hive_state::HIVE_QUEEN_ACTIVE);
    assert!(snap_a.permissions.allow_self_tools);
    assert!(snap_a.permissions.allow_autonomous_pulse);

    assert_eq!(snap_b.active_agents_count, 0);
    assert_eq!(snap_b.attention_count, 1);
    assert_eq!(snap_b.queen.status, crate::hive_state::HIVE_QUEEN_IDLE);
    assert!(!snap_b.permissions.allow_self_tools);
    assert!(!snap_b.permissions.allow_autonomous_pulse);

    // Count only this project's work, including a one-field scope and workspace reads.
    for (task, kind, payload) in [
        (
            "task-a-1",
            "hive.task.scope",
            serde_json::json!({"project_id": id_a}),
        ),
        (
            "child-a-1",
            "tool.started",
            serde_json::json!({"tool_name": "eva_workspace_read_file", "arguments": "{\"path\":\"src/lib.rs\"}"}),
        ),
        (
            "child-a-1",
            "tool.started",
            serde_json::json!({"tool_name": "edit", "arguments": "{\"path\":\"src/lib.rs\"}"}),
        ),
        (
            "child-b-1",
            "tool.started",
            serde_json::json!({"tool_name": "read", "arguments": "{\"path\":\"other.rs\"}"}),
        ),
        (
            "task-a-1",
            "task.started",
            serde_json::json!({"prompt": "[redacted message content]"}),
        ),
    ] {
        journal
            .record_audit(
                task,
                kind,
                &serde_json::to_vec(&payload).expect("activity payload"),
            )
            .await
            .expect("record activity");
    }

    // Lazy detail only returns agents for the requested project.
    let detail_a = bridge
        .hive_project_detail(&generated::HiveProjectDetailCommand {
            schema_version: 1,
            request_id: "d1".into(),
            project_id: id_a.clone(),
            include_agents: true,
            include_chat: false,
            chat_limit: 10,
        })
        .await
        .expect("detail A");
    let detail_a_json: serde_json::Value =
        serde_json::from_slice(&detail_a).expect("json detail A");
    assert_eq!(
        detail_a_json["active_agents"].as_array().map(|v| v.len()),
        Some(1)
    );
    assert_eq!(detail_a_json["active_agents"][0]["id"], "child-a-1");
    assert_eq!(
        detail_a_json["history"]["periods"]["day"]["tasks_started"],
        1
    );
    assert_eq!(detail_a_json["history"]["periods"]["day"]["read_calls"], 1);
    assert_eq!(
        detail_a_json["history"]["periods"]["day"]["file_write_calls"],
        1
    );
    assert_eq!(
        detail_a_json["history"]["periods"]["day"]["files_targeted"],
        1
    );

    assert_eq!(
        detail_a_json["history"]["periods"]["day"]["child_failures"],
        0
    );
    assert_eq!(
        detail_a_json["history"]["periods"]["day"]["task_failure_details"],
        serde_json::json!([])
    );
    journal
        .record_audit(
            "task-b-1",
            "task.failed",
            &serde_json::to_vec(&serde_json::json!({
                "error": "permission denied for private-path-example",
            }))
            .expect("failure payload"),
        )
        .await
        .expect("record failure B");
    let detail_b = bridge
        .hive_project_detail(&generated::HiveProjectDetailCommand {
            schema_version: 1,
            request_id: "d2".into(),
            project_id: id_b.clone(),
            include_agents: false,
            include_chat: false,
            chat_limit: 10,
        })
        .await
        .expect("detail B");
    let detail_b_json: serde_json::Value =
        serde_json::from_slice(&detail_b).expect("json detail B");
    let day_b = &detail_b_json["history"]["periods"]["day"];
    assert_eq!(day_b["tasks_failed"], 1);
    assert_eq!(day_b["child_failures"], 1);
    assert_eq!(
        day_b["task_failure_details"][0]["error_code"],
        "permission_denied"
    );
    assert_eq!(day_b["child_failure_details"][0]["role"], "researcher");
    assert!(day_b["child_failure_details"][0]["error_code"].is_null());
    assert!(!day_b.to_string().contains("private-path-example"));
    assert!(!day_b.to_string().contains("child-b-1"));

    // Pausing preserves A's active work, history and permissions. B is unaffected.
    for (operation, paused) in [("pause", true), ("resume", false), ("pause", true)] {
        let response = bridge
            .hive_project_lifecycle(&generated::HiveProjectLifecycleCommand {
                schema_version: 1,
                request_id: format!("state-{operation}"),
                operation: operation.into(),
                project_id: id_a.clone(),
                path: String::new(),
                name: String::new(),
                permissions_json: String::new(),
            })
            .await
            .expect("change project participation");
        let result: serde_json::Value = serde_json::from_slice(&response).expect("lifecycle JSON");
        assert_eq!(result["accepted"], true);
        assert_eq!(result["paused"], paused);
        let fresh = bridge
            .hive_state_snapshot_with_options(true)
            .await
            .expect("reload snapshot");
        let a = fresh
            .projects
            .iter()
            .find(|p| p.project_id == id_a)
            .expect("A remains registered");
        let b = fresh
            .projects
            .iter()
            .find(|p| p.project_id == id_b)
            .expect("B remains registered");
        assert_eq!(a.paused, paused);
        assert_eq!(a.active_agents_count, 1);
        assert_eq!(a.permissions, snap_a.permissions);
        assert!(!b.paused);
        assert_eq!(b.attention_count, 1);
    }

    // Removing project A drains its active tasks without touching project B.
    let removed = bridge
        .hive_project_lifecycle(&generated::HiveProjectLifecycleCommand {
            schema_version: 1,
            request_id: "rm1".into(),
            operation: "remove".into(),
            project_id: id_a.clone(),
            path: String::new(),
            name: String::new(),
            permissions_json: String::new(),
        })
        .await
        .expect("remove A");
    let removed_json: serde_json::Value = serde_json::from_slice(&removed).expect("json removed");
    assert_eq!(removed_json["accepted"], true);
    let drained = removed_json["drained_tasks"]
        .as_array()
        .expect("drained array");
    assert!(drained.iter().any(|v| v.as_str() == Some("task-a-1")));

    let after_snapshot = bridge
        .hive_state_snapshot_with_options(true)
        .await
        .expect("Hive snapshot");
    assert_eq!(after_snapshot.projects.len(), 1);
    assert_eq!(after_snapshot.projects[0].project_id, id_b);
    assert_eq!(after_snapshot.projects[0].attention_count, 1);
}

#[tokio::test]
async fn hive_state_snapshot_retains_active_agents_beyond_512_noise_events() {
    let dir = tempfile::tempdir().expect("tempdir");
    let proj_a_dir = dir.path().join("proj-a");
    std::fs::create_dir_all(&proj_a_dir).expect("mkdir proj-a");
    let journal = EventJournal::open(dir.path().join("events.db")).expect("open journal");
    let mut settings = crate::hive_settings::HiveSettings::default();
    let project = settings
        .register_project(
            &proj_a_dir.to_string_lossy(),
            Some("Project A"),
            Default::default(),
        )
        .expect("register A")
        .clone();
    journal
        .save_hive_settings(&settings)
        .await
        .expect("save settings");

    let child_payload = serde_json::to_vec(&serde_json::json!({
        "child_task_id": "child-long-1",
        "parent_task_id": "eva-pulse-1",
        "project_id": project.project_id,
        "role": "researcher",
        "display_name": "Исследователь архитектуры",
        "state": "running"
    }))
    .expect("json");
    journal
        .record_audit("eva-pulse-1", "child.workflow", &child_payload)
        .await
        .expect("record child");
    for _ in 0..600 {
        journal
            .record_audit("child-long-1", "tool.started", br#"{"tool_name":"read"}"#)
            .await
            .expect("record noise");
    }

    let bridge = IpcBridge::new(journal.clone());
    let snapshot = bridge
        .hive_state_snapshot_with_options(true)
        .await
        .expect("Hive snapshot");
    assert_eq!(snapshot.metrics.total_agents_online, 1);
    assert_eq!(snapshot.active_agents.len(), 1);
    assert_eq!(snapshot.active_agents[0].id, "child-long-1");
}

#[tokio::test]
async fn manage_worktree_lease_treats_active_coordinator_task_as_active_run() {
    let dir = tempfile::tempdir().expect("tempdir");
    let journal =
        EventJournal::open(dir.path().join("worktree-lease-active.db")).expect("journal opens");
    let (coordinator, _events) = TaskCoordinator::new_with_journal(16, None, journal.clone());
    let bridge = IpcBridge::with_coordinator(journal, coordinator.clone());
    let task_id = "eva-pulse-active-task-1";

    let before = bridge
        .manage_worktree_lease(&generated::ManageWorktreeLeaseCommand {
            schema_version: 1,
            request_id: "w1".into(),
            operation: "has_active_run".into(),
            worktree_id: String::new(),
            task_id: task_id.into(),
            base_root: String::new(),
            branch: String::new(),
            root_ref: String::new(),
            base_commit: String::new(),
        })
        .await
        .expect("has_active_run before");
    let before_json: serde_json::Value = serde_json::from_slice(&before).expect("json before");
    assert_eq!(before_json["active"], false);

    coordinator.insert_active_task_for_test(task_id).await;
    let during = bridge
        .manage_worktree_lease(&generated::ManageWorktreeLeaseCommand {
            schema_version: 1,
            request_id: "w2".into(),
            operation: "has_active_run".into(),
            worktree_id: String::new(),
            task_id: task_id.into(),
            base_root: String::new(),
            branch: String::new(),
            root_ref: String::new(),
            base_commit: String::new(),
        })
        .await
        .expect("has_active_run during");
    let during_json: serde_json::Value = serde_json::from_slice(&during).expect("json during");
    assert_eq!(during_json["active"], true);

    coordinator.remove_active_task_for_test(task_id).await;
    let after = bridge
        .manage_worktree_lease(&generated::ManageWorktreeLeaseCommand {
            schema_version: 1,
            request_id: "w3".into(),
            operation: "has_active_run".into(),
            worktree_id: String::new(),
            task_id: task_id.into(),
            base_root: String::new(),
            branch: String::new(),
            root_ref: String::new(),
            base_commit: String::new(),
        })
        .await
        .expect("has_active_run after");
    let after_json: serde_json::Value = serde_json::from_slice(&after).expect("json after");
    assert_eq!(after_json["active"], false);
}
