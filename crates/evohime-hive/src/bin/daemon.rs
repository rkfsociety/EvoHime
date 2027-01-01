//! Standalone entry point for the `evohime-hive-daemon` process.

#![cfg_attr(
    not(test),
    deny(clippy::unwrap_used, clippy::expect_used, clippy::panic)
)]

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::fs::{File, OpenOptions};
use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::{Arc, RwLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use evohime_desktop_ipc::{generated, session, transport};
use evohime_hive::city_map::{
    assemble_snapshot, bind_island_to_workspace, canonical_path_string, embedded_capital_island,
    offline_snapshot, parse_hive_city_blueprint, prepare_island,
    repository_fingerprint_with_deadline, resolve_repo_root, satellite_id_for, scan_island,
    unavailable_island, CityIsland, CityIslandRole, CityIslandSource, CityIslandStatus,
    CityIslandUnavailableReason, HiveCityBlueprint, HiveCityMapSnapshot, RepoFingerprint,
    CAPITAL_ISLAND_ID, MAX_REPO_SCAN_DURATION, MAX_SATELLITES, MAX_TOTAL_SCAN_DURATION,
};
use evohime_hive::honeycomb_db::ProjectSurveyRecord;
#[cfg(unix)]
use evohime_hive::pulse::HIVE_OBSERVATION_CONTROL_SOCKET_ENV;
use evohime_hive::pulse::{
    HiveObservationControlRequest, HiveObservationController, HiveObservationDaemon,
    ProjectSurveyStore, DEFAULT_HIVE_OBSERVATION_CONTROL_PIPE, HIVE_OBSERVATION_CONTROL_PIPE_ENV,
};
use evohime_hive::settings::HiveSettings;
use evohime_hive::state::{HiveStateSnapshot, HiveStateSnapshotExt as _};
use evohime_hive_contract::{
    BoxFuture, HiveContractError, HiveCoordinator, HiveDispatchWindows, HiveEventRecord,
    HiveJournalProvider, HiveModelUsage, HiveTaskDispatchRequest, HiveTelemetrySink,
    HiveWorktreeLeaseRequest, WorkspaceProvider,
};
use evohime_model_gateway::ModelGatewayConfig;
use prost::Message;
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::sync::Mutex;

const MAX_INTERLEAVED_EVENTS: usize = 128;

#[cfg(windows)]
type CoreIpcStream = tokio::net::windows::named_pipe::NamedPipeClient;
#[cfg(unix)]
type CoreIpcStream = tokio::net::UnixStream;

struct CoreIpcSession<S> {
    stream: S,
    client_id: String,
    core_instance_id: String,
    session_epoch: u64,
}

impl<S> CoreIpcSession<S>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    async fn connect(
        stream: S,
        context: &session::LaunchContext,
    ) -> Result<Self, HiveContractError> {
        context.validate().map_err(|error| {
            HiveContractError::Unavailable(format!("invalid launch context: {error}"))
        })?;
        let client_id = format!("hive-{}", uuid::Uuid::new_v4());
        let mut session = Self {
            stream,
            client_id: client_id.clone(),
            core_instance_id: String::new(),
            session_epoch: 0,
        };
        let challenge = session.read_event().await?;
        let nonce = challenge_nonce(&challenge)?;
        let proof = context.secret.proof("shell", &client_id, &nonce);
        session
            .write_command(generated::CommandEnvelope {
                protocol: Some(generated::ProtocolVersion { major: 1, minor: 0 }),
                request_id: uuid::Uuid::new_v4().to_string(),
                client_id: client_id.clone(),
                core_instance_id: String::new(),
                session_epoch: 0,
                command: Some(generated::command_envelope::Command::Handshake(
                    generated::Handshake {
                        protocol: Some(generated::ProtocolVersion { major: 1, minor: 0 }),
                        client_id: client_id.clone(),
                        session_id: client_id,
                        session_epoch: 0,
                        last_event_sequence: 0,
                        capabilities: vec!["hive-daemon".into()],
                        client_role: "shell".into(),
                        nonce,
                        proof,
                    },
                )),
            })
            .await?;
        let ready = session.read_event().await?;
        (session.core_instance_id, session.session_epoch) = ready_generation(&ready)?;
        Ok(session)
    }

    fn command_envelope(
        &self,
        command: generated::command_envelope::Command,
    ) -> generated::CommandEnvelope {
        generated::CommandEnvelope {
            protocol: Some(generated::ProtocolVersion { major: 1, minor: 0 }),
            request_id: uuid::Uuid::new_v4().to_string(),
            client_id: self.client_id.clone(),
            core_instance_id: self.core_instance_id.clone(),
            session_epoch: self.session_epoch,
            command: Some(command),
        }
    }

    async fn write_command(
        &mut self,
        command: generated::CommandEnvelope,
    ) -> Result<(), HiveContractError> {
        transport::write_frame(&mut self.stream, &command.encode_to_vec())
            .await
            .map_err(|error| HiveContractError::Unavailable(format!("IPC write failed: {error}")))
    }

    async fn read_event(&mut self) -> Result<generated::EventEnvelope, HiveContractError> {
        let payload = transport::read_frame(&mut self.stream)
            .await
            .map_err(|error| HiveContractError::Unavailable(format!("IPC read failed: {error}")))?;
        let event = generated::EventEnvelope::decode(payload.as_slice()).map_err(|error| {
            HiveContractError::Serialization(format!("IPC event decode failed: {error}"))
        })?;
        validate_event_generation(&event, &self.core_instance_id, self.session_epoch)?;
        Ok(event)
    }

    async fn wait_for_event_type(
        &mut self,
        expected_event_type: &str,
    ) -> Result<generated::EventEnvelope, HiveContractError> {
        for _ in 0..=MAX_INTERLEAVED_EVENTS {
            let event = self.read_event().await?;
            if expected_event_type == "hive_state.snapshot"
                && event.event_type == "hive_state.unavailable"
            {
                return Err(HiveContractError::Unavailable(
                    "Core could not read Hive settings".into(),
                ));
            }
            if event.event_type == expected_event_type {
                return Ok(event);
            }
        }
        Err(HiveContractError::Unavailable(format!(
            "timed out waiting for IPC response '{expected_event_type}'"
        )))
    }
}

fn challenge_nonce(event: &generated::EventEnvelope) -> Result<String, HiveContractError> {
    let Some(generated::event_envelope::Event::AuthChallenge(challenge)) = &event.event else {
        return Err(HiveContractError::Unavailable(
            "authentication failed: challenge missing".into(),
        ));
    };
    let now_ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()
        .and_then(|duration| u64::try_from(duration.as_millis()).ok());
    if challenge.expires_at_ms == 0
        || now_ms.is_none()
        || now_ms.is_some_and(|now| challenge.expires_at_ms <= now)
        || challenge.nonce.len() != session::NONCE_BYTES * 2
        || !challenge.nonce.bytes().all(|byte| byte.is_ascii_hexdigit())
    {
        return Err(HiveContractError::Unavailable(
            "authentication failed: challenge invalid".into(),
        ));
    }
    Ok(challenge.nonce.clone())
}

fn ready_generation(event: &generated::EventEnvelope) -> Result<(String, u64), HiveContractError> {
    if !matches!(
        &event.event,
        Some(generated::event_envelope::Event::Ready(_))
    ) {
        return Err(HiveContractError::Unavailable(
            "authentication failed: Core did not become ready".into(),
        ));
    }
    if event.core_instance_id.is_empty() || event.session_epoch == 0 {
        return Err(HiveContractError::Unavailable(
            "authentication failed: Core generation is invalid".into(),
        ));
    }
    Ok((event.core_instance_id.clone(), event.session_epoch))
}

fn validate_event_generation(
    event: &generated::EventEnvelope,
    core_instance_id: &str,
    session_epoch: u64,
) -> Result<(), HiveContractError> {
    if core_instance_id.is_empty() {
        return Ok(());
    }
    if event.core_instance_id != core_instance_id || event.session_epoch != session_epoch {
        return Err(HiveContractError::Unavailable(
            "Core generation changed during IPC session".into(),
        ));
    }
    Ok(())
}

#[cfg(windows)]
async fn open_core_stream() -> Result<(CoreIpcStream, session::LaunchContext), HiveContractError> {
    use tokio::net::windows::named_pipe::ClientOptions;

    let context_path = std::env::var_os("EVOHIME_LAUNCH_CONTEXT")
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var_os("LOCALAPPDATA")
                .map(|value| PathBuf::from(value).join("EvoHime/runtime/session.json"))
        })
        .ok_or_else(|| {
            HiveContractError::Unavailable("launch context path is not configured".into())
        })?;
    let context = session::read_launch_context(&context_path).map_err(|error| {
        HiveContractError::Unavailable(format!(
            "failed to read launch context '{}': {error}",
            context_path.display()
        ))
    })?;
    let pipe = ClientOptions::new()
        .open(&context.pipe_name)
        .map_err(|error| {
            HiveContractError::Unavailable(format!(
                "failed to open Core named pipe '{}': {error}",
                context.pipe_name
            ))
        })?;
    Ok((pipe, context))
}

#[cfg(unix)]
async fn open_core_stream() -> Result<(CoreIpcStream, session::LaunchContext), HiveContractError> {
    use evohime_desktop_ipc::unix_runtime::{read_private_launch_context, UnixRuntimePaths};

    let paths = UnixRuntimePaths::current().map_err(|error| {
        HiveContractError::Unavailable(format!("Linux runtime directory is unavailable: {error}"))
    })?;
    let context_path = std::env::var_os("EVOHIME_LAUNCH_CONTEXT")
        .map(PathBuf::from)
        .unwrap_or(paths.launch_context);
    let context = read_private_launch_context(&context_path).map_err(|error| {
        HiveContractError::Unavailable(format!(
            "failed to read launch context '{}': {error}",
            context_path.display()
        ))
    })?;
    let stream = tokio::net::UnixStream::connect(&paths.socket_path)
        .await
        .map_err(|error| {
            HiveContractError::Unavailable(format!(
                "failed to connect to Core socket '{}': {error}",
                paths.socket_path.display()
            ))
        })?;
    Ok((stream, context))
}

struct CoreIpcClient {
    session: Mutex<CoreIpcSession<CoreIpcStream>>,
    last_rate_limit_sync: std::sync::Mutex<Option<std::time::Instant>>,
}

impl CoreIpcClient {
    async fn connect() -> Result<Self, HiveContractError> {
        let (stream, context) = open_core_stream().await?;
        let session = CoreIpcSession::connect(stream, &context).await?;
        Ok(Self {
            session: Mutex::new(session),
            last_rate_limit_sync: std::sync::Mutex::new(None),
        })
    }

    async fn fetch_hive_state(&self) -> Result<HiveStateSnapshot, HiveContractError> {
        let mut session = self.session.lock().await;
        let command = session.command_envelope(generated::command_envelope::Command::HiveState(
            generated::HiveStateCommand {
                schema_version: 1,
                request_id: uuid::Uuid::new_v4().to_string(),
            },
        ));
        session.write_command(command).await?;
        let event = session.wait_for_event_type("hive_state.snapshot").await?;
        serde_json::from_slice::<HiveStateSnapshot>(&event.payload).map_err(|error| {
            HiveContractError::Serialization(format!(
                "failed to decode hive_state.snapshot: {error}"
            ))
        })
    }

    async fn set_hive_setting(&self, key: &str, value: &str) -> Result<(), HiveContractError> {
        let mut session = self.session.lock().await;
        let command =
            session.command_envelope(generated::command_envelope::Command::SetHiveSetting(
                generated::SetHiveSettingCommand {
                    schema_version: 1,
                    request_id: uuid::Uuid::new_v4().to_string(),
                    key: key.to_owned(),
                    value: value.to_owned(),
                },
            ));
        session.write_command(command).await?;
        let _ = session.wait_for_event_type("hive_settings.saved").await?;
        Ok(())
    }

    async fn set_hive_settings(&self, payload: &str) -> Result<(), HiveContractError> {
        self.set_hive_setting("hive_settings", payload).await
    }

    async fn dispatch_task(
        &self,
        request: HiveTaskDispatchRequest,
    ) -> Result<(), HiveContractError> {
        let mut session = self.session.lock().await;
        let command = session.command_envelope(generated::command_envelope::Command::StartTask(
            build_start_task(request),
        ));
        session.write_command(command).await.map_err(|error| {
            HiveContractError::Dispatch(format!("failed to dispatch task over IPC: {error}"))
        })
    }

    async fn cancel_task(&self, task_id: String) -> Result<(), HiveContractError> {
        let mut session = self.session.lock().await;
        let command = session.command_envelope(generated::command_envelope::Command::StopTask(
            generated::StopTask { task_id },
        ));
        session.write_command(command).await.map_err(|error| {
            HiveContractError::Dispatch(format!("failed to cancel task over IPC: {error}"))
        })
    }

    async fn latest_sequence(&self) -> Result<i64, HiveContractError> {
        let mut session = self.session.lock().await;
        let command = session.command_envelope(
            generated::command_envelope::Command::ResyncRequest(generated::ResyncRequest {
                after_sequence: i64::MAX as u64,
                max_events: 1,
                include_full_snapshot: false,
            }),
        );
        session.write_command(command).await?;
        let event = session.wait_for_event_type("resync.end").await?;
        let payload: serde_json::Value =
            serde_json::from_slice(&event.payload).map_err(|error| {
                HiveContractError::Serialization(format!("failed to decode resync.end: {error}"))
            })?;
        let latest = payload
            .get("latest_sequence")
            .and_then(serde_json::Value::as_u64)
            .ok_or_else(|| {
                HiveContractError::Serialization("resync.end missing latest_sequence".into())
            })?;
        i64::try_from(latest).map_err(|_| {
            HiveContractError::Serialization(format!("latest_sequence overflows i64: {latest}"))
        })
    }

    async fn replay_events(
        &self,
        after_sequence: i64,
        limit: usize,
    ) -> Result<Vec<HiveEventRecord>, HiveContractError> {
        if limit == 0 {
            return Ok(Vec::new());
        }
        let mut session = self.session.lock().await;
        let after = u64::try_from(after_sequence.max(0)).unwrap_or(0);
        let command = session.command_envelope(generated::command_envelope::Command::ReplayEvents(
            generated::ReplayEvents {
                after_sequence: after,
            },
        ));
        session.write_command(command).await?;
        let mut records = Vec::new();
        for _ in 0..=(1_000 + MAX_INTERLEAVED_EVENTS) {
            let event = session.read_event().await?;
            if event.event_type == "replay.end" {
                return Ok(records);
            }
            if matches!(
                event.event,
                Some(generated::event_envelope::Event::ReplayGap(_))
            ) || event.event_type == "replay.gap"
            {
                tracing::debug!(
                    after_sequence = after,
                    "received replay_gap during Core IPC replay_events"
                );
                continue;
            }
            if event.sequence_id > 0 && records.len() < limit {
                if let Ok(sequence_id) = i64::try_from(event.sequence_id) {
                    records.push(HiveEventRecord {
                        sequence_id,
                        task_id: event.task_id,
                        event_type: event.event_type,
                        payload: event.payload,
                        created_at_ms: 0,
                    });
                }
            }
        }
        Err(HiveContractError::Unavailable(
            "timed out waiting for IPC response 'replay.end'".into(),
        ))
    }

    async fn submit_hive_audit(
        &self,
        task_id: &str,
        event_type: &str,
        payload: &[u8],
    ) -> Result<(), HiveContractError> {
        let mut session = self.session.lock().await;
        let command =
            session.command_envelope(generated::command_envelope::Command::SubmitHiveAudit(
                generated::SubmitHiveAuditCommand {
                    schema_version: 1,
                    request_id: uuid::Uuid::new_v4().to_string(),
                    task_id: task_id.to_owned(),
                    event_type: event_type.to_owned(),
                    payload: payload.to_vec(),
                },
            ));
        session.write_command(command).await?;
        let event = session.wait_for_event_type("hive_audit.submitted").await?;
        let response: serde_json::Value =
            serde_json::from_slice(&event.payload).map_err(|error| {
                HiveContractError::Serialization(format!(
                    "failed to decode hive_audit.submitted: {error}"
                ))
            })?;
        if response
            .get("accepted")
            .and_then(serde_json::Value::as_bool)
            == Some(true)
        {
            Ok(())
        } else {
            let reason = response
                .get("error_code")
                .and_then(serde_json::Value::as_str)
                .unwrap_or("unknown");
            Err(HiveContractError::Storage(format!(
                "submit_hive_audit rejected: {reason}"
            )))
        }
    }

    async fn prune_signal_records(
        &self,
        event_types: &[&str],
        keep_limit: usize,
    ) -> Result<(), HiveContractError> {
        let mut session = self.session.lock().await;
        let command = session.command_envelope(
            generated::command_envelope::Command::PruneHiveSignalRecords(
                generated::PruneHiveSignalRecordsCommand {
                    schema_version: 1,
                    request_id: uuid::Uuid::new_v4().to_string(),
                    event_types: event_types.iter().map(|s| (*s).to_owned()).collect(),
                    keep_limit: u32::try_from(keep_limit).unwrap_or(u32::MAX),
                },
            ),
        );
        session.write_command(command).await?;
        let _ = session.wait_for_event_type("hive_signals.pruned").await?;
        Ok(())
    }

    async fn get_hive_model_usage(
        &self,
        request: generated::GetHiveModelUsageCommand,
    ) -> Result<serde_json::Value, HiveContractError> {
        let mut session = self.session.lock().await;
        let command = session.command_envelope(
            generated::command_envelope::Command::GetHiveModelUsage(request),
        );
        session.write_command(command).await?;
        let event = session
            .wait_for_event_type("hive_model_usage.snapshot")
            .await?;
        let response: serde_json::Value =
            serde_json::from_slice(&event.payload).map_err(|error| {
                HiveContractError::Serialization(format!(
                    "failed to decode hive_model_usage.snapshot: {error}"
                ))
            })?;
        sync_rate_limits_from_payload(&response);
        if response.get("ok").and_then(serde_json::Value::as_bool) != Some(true) {
            let reason = response
                .get("error_code")
                .and_then(serde_json::Value::as_str)
                .unwrap_or("unavailable");
            return Err(HiveContractError::Unavailable(format!(
                "get_hive_model_usage failed: {reason}"
            )));
        }
        Ok(response)
    }

    async fn manage_worktree_lease(
        &self,
        request: generated::ManageWorktreeLeaseCommand,
    ) -> Result<serde_json::Value, HiveContractError> {
        let mut session = self.session.lock().await;
        let command = session.command_envelope(
            generated::command_envelope::Command::ManageWorktreeLease(request),
        );
        session.write_command(command).await?;
        let event = session.wait_for_event_type("hive_worktree.managed").await?;
        serde_json::from_slice(&event.payload).map_err(|error| {
            HiveContractError::Serialization(format!(
                "failed to decode hive_worktree.managed: {error}"
            ))
        })
    }

    async fn filter_hive_root_tasks(
        &self,
        roots: Vec<String>,
    ) -> Result<Vec<String>, HiveContractError> {
        let mut session = self.session.lock().await;
        let command =
            session.command_envelope(generated::command_envelope::Command::FilterHiveRootTasks(
                generated::FilterHiveRootTasksCommand {
                    schema_version: 1,
                    request_id: uuid::Uuid::new_v4().to_string(),
                    roots,
                },
            ));
        session.write_command(command).await?;
        let event = session
            .wait_for_event_type("hive_root_tasks.filtered")
            .await?;
        let response: serde_json::Value =
            serde_json::from_slice(&event.payload).map_err(|error| {
                HiveContractError::Serialization(format!(
                    "failed to decode hive_root_tasks.filtered: {error}"
                ))
            })?;
        let items = response
            .get("roots")
            .and_then(serde_json::Value::as_array)
            .ok_or_else(|| {
                HiveContractError::Serialization("hive_root_tasks.filtered missing roots".into())
            })?;
        Ok(items
            .iter()
            .filter_map(|item| item.as_str().map(str::to_owned))
            .collect())
    }

    async fn replay_recent_events_by_types(
        &self,
        event_types: &[&str],
        limit: usize,
    ) -> Result<Vec<HiveEventRecord>, HiveContractError> {
        if event_types.is_empty() || limit == 0 {
            return Ok(Vec::new());
        }
        let mut session = self.session.lock().await;
        let command = session.command_envelope(
            generated::command_envelope::Command::ReplayHiveProjectionEvents(
                generated::ReplayHiveProjectionEventsCommand {
                    schema_version: 1,
                    request_id: uuid::Uuid::new_v4().to_string(),
                    event_types: event_types
                        .iter()
                        .map(|value| (*value).to_owned())
                        .collect(),
                    limit: u32::try_from(limit.min(512)).unwrap_or(512),
                },
            ),
        );
        session.write_command(command).await?;
        let event = session
            .wait_for_event_type("hive_projection_events.snapshot")
            .await?;
        let response: serde_json::Value =
            serde_json::from_slice(&event.payload).map_err(|error| {
                HiveContractError::Serialization(format!(
                    "failed to decode hive_projection_events.snapshot: {error}"
                ))
            })?;
        let items = response
            .get("events")
            .and_then(serde_json::Value::as_array)
            .ok_or_else(|| {
                HiveContractError::Serialization(
                    "hive_projection_events.snapshot missing events".into(),
                )
            })?;
        let mut records = Vec::with_capacity(items.len());
        for item in items {
            records.push(
                serde_json::from_value::<HiveEventRecord>(item.clone()).map_err(|error| {
                    HiveContractError::Serialization(format!(
                        "failed to decode HiveEventRecord: {error}"
                    ))
                })?,
            );
        }
        Ok(records)
    }

    async fn sync_rate_limits_from_core(&self) {
        const SYNC_INTERVAL: std::time::Duration = std::time::Duration::from_secs(30);
        {
            let Ok(mut guard) = self.last_rate_limit_sync.lock() else {
                return;
            };
            if guard
                .as_ref()
                .is_some_and(|last| last.elapsed() < SYNC_INTERVAL)
            {
                return;
            }
            *guard = Some(std::time::Instant::now());
        }
        let mut session = self.session.lock().await;
        let command =
            session.command_envelope(generated::command_envelope::Command::HiveObservationStatus(
                generated::HiveObservationStatusCommand {
                    schema_version: 1,
                    request_id: uuid::Uuid::new_v4().to_string(),
                },
            ));
        if session.write_command(command).await.is_err() {
            return;
        }
        if let Ok(event) = session.wait_for_event_type("hive.observation_status").await {
            if let Ok(payload) = serde_json::from_slice::<serde_json::Value>(&event.payload) {
                sync_rate_limits_from_payload(&payload);
            }
        }
    }
}

fn sync_rate_limits_from_payload(payload: &serde_json::Value) {
    let Some(rate_limits) = payload
        .get("rate_limits")
        .and_then(serde_json::Value::as_object)
    else {
        return;
    };
    let details = payload
        .get("rate_limit_details")
        .and_then(serde_json::Value::as_object)
        .map(|details| {
            details
                .iter()
                .filter_map(|(model, value)| {
                    serde_json::from_value::<
                            evohime_model_gateway::rate_limit_signal::RateLimitHint,
                        >(value.clone())
                        .ok()
                        .map(|hint| (model.clone(), hint))
                })
                .collect()
        })
        .unwrap_or_default();
    evohime_model_gateway::rate_limit_signal::replace_rate_limit_observations(
        rate_limits
            .iter()
            .filter_map(|(model, until)| until.as_i64().map(|value| (model.clone(), value))),
        details,
    );
}

fn build_start_task(request: HiveTaskDispatchRequest) -> generated::StartTask {
    let client_message_id = request.task_id.clone();
    generated::StartTask {
        task_id: request.task_id,
        prompt: request.prompt,
        workspace_path: request.workspace_root.unwrap_or_default(),
        hive_project_root: request.project_root.unwrap_or_default(),
        hive_project_id: request.project_id.unwrap_or_default(),
        preferred_route_hint: request.preferred_route_hint.unwrap_or_default(),
        execution_kind: "agent".into(),
        conversation_id: "hive-system-chat".into(),
        client_message_id,
        goal_id: String::new(),
        provider: String::new(),
        profile_id: String::new(),
        model: String::new(),
        permission_mode: String::new(),
        isolation_mode: String::new(),
        reasoning_effort: String::new(),
        workspace_selection: None,
    }
}

fn snapshot_to_settings(snapshot: &HiveStateSnapshot) -> HiveSettings {
    let mut watched_repositories: Vec<String> = Vec::new();
    for repo in &snapshot.watched_repositories {
        let trimmed = repo.path.trim();
        if trimmed.is_empty()
            || watched_repositories
                .iter()
                .any(|existing| evohime_hive::settings::paths_refer_to_same_repo(existing, trimmed))
        {
            continue;
        }
        watched_repositories.push(trimmed.to_owned());
    }
    let projects: Vec<evohime_hive_contract::settings::HiveProject> = snapshot
        .projects
        .iter()
        .map(|project| evohime_hive_contract::settings::HiveProject {
            project_id: project.project_id.clone(),
            path: project.path.clone(),
            name: project.name.clone(),
            permissions: project.permissions,
            max_parallel_subagents: project.max_parallel_subagents,
        })
        .collect();
    if watched_repositories.is_empty() && !projects.is_empty() {
        for project in &projects {
            let trimmed = project.path.trim();
            if !trimmed.is_empty()
                && !watched_repositories.iter().any(|existing| {
                    evohime_hive::settings::paths_refer_to_same_repo(existing, trimmed)
                })
            {
                watched_repositories.push(trimmed.to_owned());
            }
        }
    }
    HiveSettings {
        max_parallel_subagents: snapshot.limits.max_parallel_subagents,
        max_subagents_per_worker: u32::from(snapshot.limits.max_subagents_per_worker),
        local_observation_interval_secs: snapshot.local_observation_interval_secs,
        llm_dispatch_interval_secs: snapshot.llm_dispatch_interval_secs,
        daily_budget_usd: snapshot.daily_budget_usd,
        projects,
        paused_project_ids: snapshot
            .projects
            .iter()
            .filter(|project| project.paused)
            .map(|project| project.project_id.clone())
            .collect(),
        watched_repositories,
        project_permissions: snapshot.project_permissions.clone(),
        hive_execution_backend: snapshot.hive_execution_backend,
        hive_codex_model: snapshot.hive_codex_model.clone(),
        hive_codex_reasoning_effort: snapshot.hive_codex_reasoning_effort.clone(),
        hive_provider_profile: snapshot.hive_provider_profile.clone(),
        hive_model: snapshot.hive_model.clone(),
        hive_fallback_provider_profile: snapshot.hive_fallback_provider_profile.clone(),
        hive_fallback_model: snapshot.hive_fallback_model.clone(),
        hive_provider_limits: snapshot.hive_provider_limits,
        hive_request_interval_ms: snapshot.hive_request_interval_ms,
        hive_fallback_provider_limits: snapshot.hive_fallback_provider_limits,
        hive_daily_token_quota: snapshot.hive_daily_token_quota,
        hive_fallback_daily_token_quota: snapshot.hive_fallback_daily_token_quota,
        hive_token_quota_configured: snapshot.hive_token_quota_configured,
        hive_fallback_token_quota_configured: snapshot.hive_fallback_token_quota_configured,
        hive_quota_reset_utc_midnight: snapshot.hive_quota_reset_utc_midnight,
        hive_fallback_quota_reset_utc_midnight: snapshot.hive_fallback_quota_reset_utc_midnight,
        proactive_evolution_enabled: snapshot.proactive_evolution_enabled,
        autonomous_admission_paused: snapshot.autonomous_admission_paused,
        hive_reasoning_effort: snapshot.hive_reasoning_effort.clone(),
        hive_max_context_tokens: snapshot.hive_max_context_tokens,
        hive_context_compression_tokens: snapshot.hive_context_compression_tokens,
        hive_provider_configs: snapshot.hive_provider_configs.clone(),
        hive_fallback_provider_configs: snapshot.hive_fallback_provider_configs.clone(),
        hive_limit_settings_by_model: snapshot.hive_limit_settings_by_model,
        ..HiveSettings::default()
    }
}

const MAX_FALLBACK_AUDIT_CACHE: usize = 512;

struct RealIpcJournalProvider {
    client: Arc<CoreIpcClient>,
    fallback_audit_cache: std::sync::Mutex<VecDeque<(String, String, Vec<u8>)>>,
}

impl RealIpcJournalProvider {
    fn new(client: Arc<CoreIpcClient>) -> Self {
        Self {
            client,
            fallback_audit_cache: std::sync::Mutex::new(VecDeque::new()),
        }
    }

    fn push_fallback_audit(&self, task_id: &str, event_type: &str, payload: &[u8]) {
        let Ok(mut cache) = self.fallback_audit_cache.lock() else {
            return;
        };
        if cache.len() >= MAX_FALLBACK_AUDIT_CACHE {
            cache.pop_front();
        }
        cache.push_back((task_id.to_owned(), event_type.to_owned(), payload.to_vec()));
    }

    async fn flush_fallback_audit(&self) {
        let pending: Vec<(String, String, Vec<u8>)> = {
            let Ok(mut cache) = self.fallback_audit_cache.lock() else {
                return;
            };
            cache.drain(..).collect()
        };
        for (idx, (task_id, event_type, payload)) in pending.iter().enumerate() {
            if let Err(error) = self
                .client
                .submit_hive_audit(task_id, event_type, payload)
                .await
            {
                tracing::warn!(
                    error = %error,
                    "failed to flush buffered fallback audit record to Core IPC"
                );
                for (rem_task, rem_type, rem_payload) in pending.into_iter().skip(idx) {
                    self.push_fallback_audit(&rem_task, &rem_type, &rem_payload);
                }
                break;
            }
        }
    }
}

impl HiveJournalProvider for RealIpcJournalProvider {
    fn latest_sequence(&self) -> BoxFuture<'_, i64> {
        Box::pin(async move {
            match self.client.latest_sequence().await {
                Ok(sequence) => sequence,
                Err(error) => {
                    tracing::warn!(error = %error, "failed to fetch latest_sequence from Core IPC");
                    0
                }
            }
        })
    }

    fn replay_events(
        &self,
        after_sequence: i64,
        limit: usize,
    ) -> BoxFuture<'_, Result<Vec<HiveEventRecord>, HiveContractError>> {
        Box::pin(async move { self.client.replay_events(after_sequence, limit).await })
    }

    fn replay_recent_events_by_types<'a>(
        &'a self,
        event_types: &'a [&'a str],
        limit: usize,
    ) -> BoxFuture<'a, Result<Vec<HiveEventRecord>, HiveContractError>> {
        Box::pin(async move {
            match self
                .client
                .replay_recent_events_by_types(event_types, limit)
                .await
            {
                Ok(records) => Ok(records),
                Err(error) => {
                    tracing::debug!(
                        error = %error,
                        "Core IPC replay_recent_events_by_types unavailable; falling back to tail window"
                    );
                    let latest = self.client.latest_sequence().await.unwrap_or(0);
                    let window = i64::try_from(limit).unwrap_or(i64::MAX);
                    let after = latest.saturating_sub(window.saturating_sub(1));
                    let records = self.client.replay_events(after, limit).await?;
                    Ok(records
                        .into_iter()
                        .filter(|record| event_types.contains(&record.event_type.as_str()))
                        .collect())
                }
            }
        })
    }

    fn record_audit<'a>(
        &'a self,
        task_id: &'a str,
        event_type: &'a str,
        payload: &'a [u8],
    ) -> BoxFuture<'a, Result<(), HiveContractError>> {
        Box::pin(async move {
            match self
                .client
                .submit_hive_audit(task_id, event_type, payload)
                .await
            {
                Ok(()) => {
                    self.flush_fallback_audit().await;
                    Ok(())
                }
                Err(error) => {
                    tracing::warn!(
                        task_id,
                        event_type,
                        error = %error,
                        "Core IPC record_audit unavailable; buffering in local session fallback cache"
                    );
                    self.push_fallback_audit(task_id, event_type, payload);
                    Ok(())
                }
            }
        })
    }

    fn prune_signal_records<'a>(
        &'a self,
        event_types: &'a [&'a str],
        keep_limit: usize,
    ) -> BoxFuture<'a, ()> {
        Box::pin(async move {
            if let Err(error) = self
                .client
                .prune_signal_records(event_types, keep_limit)
                .await
            {
                tracing::warn!(
                    error = %error,
                    "Core IPC prune_signal_records failed; skipping prune this cycle"
                );
            }
        })
    }

    fn load_hive_settings_json(
        &self,
    ) -> BoxFuture<'_, Result<Option<serde_json::Value>, HiveContractError>> {
        Box::pin(async move {
            self.client.sync_rate_limits_from_core().await;
            let snapshot = self.client.fetch_hive_state().await?;
            let settings = snapshot_to_settings(&snapshot);
            let value = serde_json::to_value(&settings).map_err(|error| {
                HiveContractError::Serialization(format!(
                    "failed to serialize HiveSettings: {error}"
                ))
            })?;
            Ok(Some(value))
        })
    }

    fn codex_runtime_snapshot(&self) -> BoxFuture<'_, Option<HiveStateSnapshot>> {
        Box::pin(async move { self.client.fetch_hive_state().await.ok() })
    }

    fn active_hive_gateway_config(&self) -> BoxFuture<'_, Option<ModelGatewayConfig>> {
        Box::pin(async move {
            let response = self
                .client
                .get_hive_model_usage(generated::GetHiveModelUsageCommand {
                    schema_version: 1,
                    request_id: uuid::Uuid::new_v4().to_string(),
                    operation: "hive_routes".into(),
                    provider: String::new(),
                    model: String::new(),
                    route_scope: String::new(),
                    start_ms: 0,
                    now_ms: 0,
                    minute_window_ms: 0,
                    hour_window_ms: 0,
                    day_window_ms: 0,
                })
                .await;
            let routes = response
                .ok()
                .and_then(|value| value.get("routes").cloned())
                .and_then(|value| serde_json::from_value(value).ok());
            // Fail closed on Core/IPC errors, never back to stale daemon credentials.
            Some(ModelGatewayConfig {
                default_route: "hive".into(),
                routes: routes.unwrap_or_default(),
            })
        })
    }

    fn save_hive_settings_json<'a>(
        &'a self,
        settings: &'a serde_json::Value,
    ) -> BoxFuture<'a, Result<(), HiveContractError>> {
        Box::pin(async move {
            let payload = serde_json::to_string(settings).map_err(|error| {
                HiveContractError::Serialization(format!(
                    "failed to serialize HiveSettings: {error}"
                ))
            })?;
            self.client.set_hive_settings(&payload).await
        })
    }

    fn persistent_agent_roles(&self) -> BoxFuture<'_, Vec<String>> {
        Box::pin(async move {
            match self.client.fetch_hive_state().await {
                Ok(snapshot) => snapshot
                    .departments
                    .into_iter()
                    .map(|department| department.role)
                    .collect(),
                Err(_) => Vec::new(),
            }
        })
    }

    fn task_metrics(&self, _now_ms: i64) -> BoxFuture<'_, (u32, u64)> {
        Box::pin(async move {
            match self.client.fetch_hive_state().await {
                Ok(snapshot) => (
                    snapshot.metrics.tasks_today,
                    snapshot.metrics.average_task_time_sec,
                ),
                Err(_) => (0, 0),
            }
        })
    }

    fn filter_hive_root_tasks(&self, roots: Vec<String>) -> BoxFuture<'_, Vec<String>> {
        Box::pin(async move {
            match self.client.filter_hive_root_tasks(roots.clone()).await {
                Ok(filtered) => filtered,
                Err(error) => {
                    tracing::warn!(
                        error = %error,
                        "Core IPC filter_hive_root_tasks failed; keeping unfiltered roots"
                    );
                    roots
                }
            }
        })
    }

    fn model_dispatch_windows<'a>(
        &'a self,
        provider: &'a str,
        model: &'a str,
        now_ms: i64,
        minute_window_ms: i64,
        hour_window_ms: i64,
        day_window_ms: i64,
    ) -> BoxFuture<'a, Result<HiveDispatchWindows, HiveContractError>> {
        Box::pin(async move {
            let response = self
                .client
                .get_hive_model_usage(generated::GetHiveModelUsageCommand {
                    schema_version: 1,
                    request_id: uuid::Uuid::new_v4().to_string(),
                    operation: "dispatch_windows".into(),
                    provider: provider.to_owned(),
                    model: model.to_owned(),
                    route_scope: String::new(),
                    start_ms: 0,
                    now_ms,
                    minute_window_ms,
                    hour_window_ms,
                    day_window_ms,
                })
                .await?;
            let windows_val = response.get("windows").cloned().ok_or_else(|| {
                HiveContractError::Serialization("hive_model_usage.snapshot missing windows".into())
            })?;
            serde_json::from_value::<HiveDispatchWindows>(windows_val).map_err(|error| {
                HiveContractError::Serialization(format!(
                    "failed to decode HiveDispatchWindows: {error}"
                ))
            })
        })
    }

    fn model_usage_since<'a>(
        &'a self,
        start_ms: i64,
        provider: &'a str,
        model: &'a str,
    ) -> BoxFuture<'a, Result<Vec<HiveModelUsage>, HiveContractError>> {
        Box::pin(async move {
            let response = self
                .client
                .get_hive_model_usage(generated::GetHiveModelUsageCommand {
                    schema_version: 1,
                    request_id: uuid::Uuid::new_v4().to_string(),
                    operation: "model_usage".into(),
                    provider: provider.to_owned(),
                    model: model.to_owned(),
                    route_scope: String::new(),
                    start_ms,
                    now_ms: 0,
                    minute_window_ms: 0,
                    hour_window_ms: 0,
                    day_window_ms: 0,
                })
                .await?;
            let usage_val = response.get("usage").cloned().ok_or_else(|| {
                HiveContractError::Serialization("hive_model_usage.snapshot missing usage".into())
            })?;
            serde_json::from_value::<Vec<HiveModelUsage>>(usage_val).map_err(|error| {
                HiveContractError::Serialization(format!(
                    "failed to decode HiveModelUsage list: {error}"
                ))
            })
        })
    }

    fn route_tokens_since<'a>(
        &'a self,
        start_ms: i64,
        route_scope: &'a str,
    ) -> BoxFuture<'a, Result<u64, HiveContractError>> {
        Box::pin(async move {
            let response = self
                .client
                .get_hive_model_usage(generated::GetHiveModelUsageCommand {
                    schema_version: 1,
                    request_id: uuid::Uuid::new_v4().to_string(),
                    operation: "route_tokens".into(),
                    provider: String::new(),
                    model: String::new(),
                    route_scope: route_scope.to_owned(),
                    start_ms,
                    now_ms: 0,
                    minute_window_ms: 0,
                    hour_window_ms: 0,
                    day_window_ms: 0,
                })
                .await?;
            response
                .get("tokens")
                .and_then(serde_json::Value::as_u64)
                .ok_or_else(|| {
                    HiveContractError::Serialization(
                        "hive_model_usage.snapshot missing tokens".into(),
                    )
                })
        })
    }

    fn route_model_tokens_since<'a>(
        &'a self,
        start_ms: i64,
        route_scope: &'a str,
    ) -> BoxFuture<'a, Result<Vec<evohime_hive_contract::HiveRouteModelTokens>, HiveContractError>>
    {
        Box::pin(async move {
            let response = self
                .client
                .get_hive_model_usage(generated::GetHiveModelUsageCommand {
                    schema_version: 1,
                    request_id: uuid::Uuid::new_v4().to_string(),
                    operation: "route_model_tokens".into(),
                    provider: String::new(),
                    model: String::new(),
                    route_scope: route_scope.to_owned(),
                    start_ms,
                    now_ms: 0,
                    minute_window_ms: 0,
                    hour_window_ms: 0,
                    day_window_ms: 0,
                })
                .await?;
            serde_json::from_value(
                response
                    .get("models")
                    .cloned()
                    .unwrap_or(serde_json::Value::Array(Vec::new())),
            )
            .map_err(|error| {
                HiveContractError::Serialization(format!(
                    "failed to decode HiveRouteModelTokens list: {error}"
                ))
            })
        })
    }

    fn register_worktree_lease(&self, request: HiveWorktreeLeaseRequest) -> BoxFuture<'_, ()> {
        Box::pin(async move {
            if let Err(error) = self
                .client
                .manage_worktree_lease(generated::ManageWorktreeLeaseCommand {
                    schema_version: 1,
                    request_id: uuid::Uuid::new_v4().to_string(),
                    operation: "register".into(),
                    worktree_id: request.worktree_id,
                    task_id: request.task_id,
                    base_root: request.base_root,
                    branch: request.branch,
                    root_ref: request.root_ref,
                    base_commit: request.base_commit,
                })
                .await
            {
                tracing::warn!(
                    error = %error,
                    "Core IPC register_worktree_lease failed; continuing without durable lease"
                );
            }
        })
    }

    fn has_active_workflow_run<'a>(&'a self, task_id: &'a str) -> BoxFuture<'a, bool> {
        Box::pin(async move {
            match self
                .client
                .manage_worktree_lease(generated::ManageWorktreeLeaseCommand {
                    schema_version: 1,
                    request_id: uuid::Uuid::new_v4().to_string(),
                    operation: "has_active_run".into(),
                    worktree_id: String::new(),
                    task_id: task_id.to_owned(),
                    base_root: String::new(),
                    branch: String::new(),
                    root_ref: String::new(),
                    base_commit: String::new(),
                })
                .await
            {
                Ok(response) => response
                    .get("active")
                    .and_then(serde_json::Value::as_bool)
                    .unwrap_or(true),
                Err(error) => {
                    tracing::warn!(
                        task_id,
                        error = %error,
                        "Core IPC has_active_workflow_run failed; assuming active"
                    );
                    true
                }
            }
        })
    }

    fn mark_worktree_cleanup_pending<'a>(&'a self, worktree_id: &'a str) -> BoxFuture<'a, ()> {
        Box::pin(async move {
            if let Err(error) = self
                .client
                .manage_worktree_lease(generated::ManageWorktreeLeaseCommand {
                    schema_version: 1,
                    request_id: uuid::Uuid::new_v4().to_string(),
                    operation: "cleanup_pending".into(),
                    worktree_id: worktree_id.to_owned(),
                    task_id: String::new(),
                    base_root: String::new(),
                    branch: String::new(),
                    root_ref: String::new(),
                    base_commit: String::new(),
                })
                .await
            {
                tracing::warn!(
                    worktree_id,
                    error = %error,
                    "Core IPC mark_worktree_cleanup_pending failed; skipping"
                );
            }
        })
    }
}

struct IpcCoordinator {
    client: Arc<CoreIpcClient>,
    journal: Arc<dyn HiveJournalProvider>,
}

impl HiveCoordinator for IpcCoordinator {
    fn dispatch_task(
        &self,
        mut request: HiveTaskDispatchRequest,
    ) -> BoxFuture<'_, Result<(), HiveContractError>> {
        let client = Arc::clone(&self.client);
        let journal = Arc::clone(&self.journal);
        Box::pin(async move {
            // Refuse paused projects before checkout synchronization or worktree creation.
            let snapshot = client.fetch_hive_state().await.map_err(|error| {
                HiveContractError::Unavailable(format!("Hive project state unavailable: {error}"))
            })?;
            // A drain must fence a delayed autonomous dispatch before Git
            // synchronization/worktree side effects. Core checks again when queued.
            if request
                .task_id
                .starts_with(evohime_hive_contract::pulse_boundary::EVA_PULSE_TASK_PREFIX)
                && snapshot.autonomous_admission_paused
            {
                return Err(HiveContractError::Unavailable(
                    "hive_autonomous_admission_paused".to_owned(),
                ));
            }
            if snapshot.projects.iter().any(|project| {
                project.paused
                    && (request.project_id.as_deref() == Some(project.project_id.as_str())
                        || request
                            .workspace_root
                            .as_deref()
                            .into_iter()
                            .chain(request.project_root.as_deref())
                            .any(|path| {
                                evohime_hive::settings::paths_refer_to_same_repo(
                                    &project.path,
                                    path,
                                )
                            }))
            }) {
                return Err(HiveContractError::Unavailable(
                    "hive_project_paused".to_owned(),
                ));
            }
            if request.workspace_root.is_none() {
                let selected = if let Some(id) = request.project_id.as_deref() {
                    snapshot
                        .projects
                        .iter()
                        .find(|project| project.project_id == id && !project.paused)
                } else if let Some(root) = request.project_root.as_deref() {
                    snapshot.projects.iter().find(|project| {
                        !project.paused
                            && evohime_hive::settings::paths_refer_to_same_repo(&project.path, root)
                    })
                } else {
                    snapshot.projects.iter().find(|project| !project.paused)
                };
                if let Some(project) = selected {
                    request.workspace_root = Some(project.path.clone());
                    request.project_root = Some(project.path.clone());
                    request.project_id = Some(project.project_id.clone());
                } else if !snapshot.projects.is_empty()
                    || request.project_id.is_some()
                    || request.project_root.is_some()
                {
                    return Err(HiveContractError::Unavailable(
                        "no enabled Hive project".to_owned(),
                    ));
                }
            }
            // A registered project with no write, command or publication rights
            // can be studied at its committed local HEAD without modifying the
            // primary checkout or waiting for an unrelated Git history operation.
            let read_only = request.workspace_root.as_deref().is_some_and(|root| {
                snapshot.projects.iter().any(|project| {
                    request.project_id.as_deref() == Some(project.project_id.as_str())
                        && !project.paused
                        && evohime_hive::settings::paths_refer_to_same_repo(&project.path, root)
                        && project.permissions.read
                        && !project.permissions.edit
                        && !project.permissions.run_commands
                        && !project.permissions.commit
                        && !project.permissions.push
                })
            });
            let lease = if let Some(ref root) = request.workspace_root {
                request.project_root = Some(root.clone());
                let top = std::process::Command::new("git")
                    .args(["-C", root, "rev-parse", "--show-toplevel"])
                    .env("LC_ALL", "C")
                    .output()
                    .map_err(|_| {
                        HiveContractError::Unavailable("hive_workspace_git_state_unknown".into())
                    })?;
                if !top.status.success() {
                    // This is the established plain-directory mode, not a
                    // fallback after a failed Git isolation attempt.
                    let non_git = top.status.code() == Some(128)
                        && String::from_utf8_lossy(&top.stderr).contains("not a git repository");
                    let no_git_marker = Path::new(root).ancestors().all(|ancestor| {
                        std::fs::symlink_metadata(ancestor.join(".git"))
                            .is_err_and(|error| error.kind() == std::io::ErrorKind::NotFound)
                    });
                    if !non_git || !no_git_marker {
                        return Err(HiveContractError::Unavailable(
                            "hive_workspace_git_state_unknown".into(),
                        ));
                    }
                    None
                } else {
                    let actual_root = Path::new(String::from_utf8_lossy(&top.stdout).trim())
                        .canonicalize()
                        .map_err(|_| {
                            HiveContractError::Unavailable(
                                "hive_workspace_git_state_unknown".into(),
                            )
                        })?;
                    let selected_root = Path::new(root).canonicalize().map_err(|_| {
                        HiveContractError::Unavailable("hive_workspace_git_state_unknown".into())
                    })?;
                    if actual_root != selected_root {
                        return Err(HiveContractError::Unavailable(
                            "hive_workspace_not_repository_root".into(),
                        ));
                    }
                    let worktree = if read_only {
                        evohime_hive::worktree::prepare_for_read_only_task(
                            Some(journal.as_ref()),
                            &request.task_id,
                            Path::new(root),
                        )
                        .await
                    } else {
                        evohime_hive::worktree::prepare_for_task(
                            Some(journal.as_ref()),
                            &request.task_id,
                            Path::new(root),
                        )
                        .await
                    }
                    .map_err(HiveContractError::Unavailable)?;
                    request.workspace_root =
                        Some(worktree.worktree_root.to_string_lossy().into_owned());
                    Some(worktree)
                }
            } else {
                None
            };
            if request.workspace_root.is_none() {
                // Older snapshots without registered identities may have a legacy watched path.
                let project_root = snapshot
                    .watched_repositories
                    .first()
                    .map(|project| project.path.clone());
                request.workspace_root = project_root.clone();
                request.project_root = project_root;
            }
            let task_id = request.task_id.clone();
            // The Survey must remember the actual isolated basis, not the HEAD
            // observed before synchronization. A direct Core acknowledgement is
            // required; the session's fallback audit cache cannot establish this.
            if let Some(worktree) = lease.as_ref() {
                if request
                    .prompt
                    .starts_with(evohime_hive_contract::pulse_boundary::SURVEY_PROMPT_HEADER)
                {
                    let result = if let (Some(project_id), Ok(root)) = (
                        request.project_id.as_deref(),
                        worktree.base_root.canonicalize(),
                    ) {
                        let payload = serde_json::json!({
                            "project_id": project_id,
                            "root": root.to_string_lossy(),
                            "base_commit": worktree.base_commit,
                            "worktree_id": worktree.worktree_id,
                        });
                        match serde_json::to_vec(&payload) {
                            Ok(bytes) => {
                                client
                                    .submit_hive_audit(
                                        &task_id,
                                        "hive.survey.workspace_basis",
                                        &bytes,
                                    )
                                    .await
                            }
                            Err(error) => Err(HiveContractError::Serialization(error.to_string())),
                        }
                    } else {
                        Err(HiveContractError::Unavailable(
                            "survey_basis_missing".into(),
                        ))
                    };
                    if let Err(error) = result {
                        evohime_hive::worktree::cleanup_if_clean(
                            Some(journal.as_ref()),
                            worktree,
                            &task_id,
                        )
                        .await;
                        return Err(error);
                    }
                }
            }
            let result = client.dispatch_task(request).await;
            if let Some(worktree) = lease {
                if result.is_err() {
                    evohime_hive::worktree::cleanup_if_clean(
                        Some(journal.as_ref()),
                        &worktree,
                        &task_id,
                    )
                    .await;
                } else {
                    tokio::spawn(async move {
                        for _ in 0..720 {
                            tokio::time::sleep(Duration::from_secs(5)).await;
                            if !journal.has_active_workflow_run(&task_id).await {
                                let allow_integrate = match journal.load_hive_settings_json().await
                                {
                                    Ok(Some(value)) => {
                                        serde_json::from_value::<HiveSettings>(value)
                                            .ok()
                                            .and_then(|settings| {
                                                let base_str = worktree.base_root.to_string_lossy();
                                                settings
                                                    .project_by_path(&base_str)
                                                    .map(|project| project.permissions.commit)
                                            })
                                            .unwrap_or(false)
                                    }
                                    _ => false,
                                };
                                let _ = evohime_hive::worktree::integrate_and_cleanup(
                                    Some(journal.as_ref()),
                                    &worktree,
                                    &task_id,
                                    allow_integrate && !read_only,
                                )
                                .await;
                                break;
                            }
                        }
                    });
                }
            }
            result
        })
    }

    fn cancel_task(&self, task_id: String) -> BoxFuture<'_, Result<(), HiveContractError>> {
        Box::pin(async move { self.client.cancel_task(task_id).await })
    }
}

struct IpcWorkspaceProvider {
    selected_model: RwLock<Option<String>>,
}

impl IpcWorkspaceProvider {
    fn new() -> Self {
        Self {
            selected_model: RwLock::new(None),
        }
    }
}

impl WorkspaceProvider for IpcWorkspaceProvider {
    fn selected_model_name(&self) -> Option<String> {
        self.selected_model
            .read()
            .ok()
            .and_then(|guard| guard.clone())
    }
}

struct FileHiveTelemetrySink {
    file: std::sync::Mutex<BufWriter<File>>,
    device_id: String,
}

impl FileHiveTelemetrySink {
    fn open_default() -> Option<Arc<Self>> {
        let data_dir = std::env::var_os("EVOHIME_DATA_DIR")
            .filter(|value| !value.is_empty())
            .map(PathBuf::from)
            .or_else(|| {
                std::env::var_os("LOCALAPPDATA")
                    .filter(|value| !value.is_empty())
                    .map(|value| PathBuf::from(value).join("EvoHime"))
            })?;
        let log_path = data_dir.join("logs").join("hive.jsonl");
        if let Some(parent) = log_path.parent() {
            if std::fs::create_dir_all(parent).is_err() {
                return None;
            }
        }
        let file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(log_path)
            .ok()?;
        Some(Arc::new(Self {
            file: std::sync::Mutex::new(BufWriter::new(file)),
            device_id: evohime_desktop_ipc::diagnostic_identity::diagnostic_device_id(&data_dir),
        }))
    }
}

impl HiveTelemetrySink for FileHiveTelemetrySink {
    fn log_event(&self, level: &str, event: &str, fields: serde_json::Value) {
        let timestamp_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|duration| duration.as_millis())
            .unwrap_or_default();
        let record = serde_json::json!({
            "timestamp_ms": timestamp_ms,
            "device_id": self.device_id,
            "level": level,
            "event": event,
            "fields": fields,
        });
        let Ok(mut writer) = self.file.lock() else {
            return;
        };
        if serde_json::to_writer(&mut *writer, &record).is_ok() {
            let _ = writer.write_all(b"\n");
            let _ = writer.flush();
        }
    }
}

fn init_tracing() {
    let filter = tracing_subscriber::EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("evohime_hive=info"));
    let _ = tracing_subscriber::fmt().with_env_filter(filter).try_init();
}

// ---------------------------------------------------------------------------
// City archipelago map runtime (plan 199.2)
// ---------------------------------------------------------------------------

/// Read timeout for one observation control connection request, agreed with
/// the 1500 ms client timeout on the shell side.
const OBSERVATION_CONTROL_READ_TIMEOUT: Duration = Duration::from_millis(1000);

/// Write timeout for one observation control connection response.
const OBSERVATION_CONTROL_WRITE_TIMEOUT: Duration = Duration::from_millis(1500);

/// One queued city-map recompute job: immutable settings projection plus the
/// wall-clock instant it was requested at.
struct CityMapJob {
    watched_repositories: Vec<String>,
    now_ms: i64,
}

/// Mutable single-flight state of the city-map recompute worker.
#[derive(Default)]
struct CityMapShared {
    /// Exactly one `spawn_blocking` worker runs while this flag is set.
    recomputing: bool,
    /// Latest queued job (replaced wholesale by newer settings); the worker
    /// drains it serially, so a request during an active scan becomes exactly
    /// one repeat pass after the current one.
    job: Option<CityMapJob>,
    /// Publish-ready islands of the last successful pass, keyed by island id.
    satellites: BTreeMap<String, CityIsland>,
    /// Repository fingerprints of the last full pass, keyed by canonical path.
    fingerprints: BTreeMap<String, RepoFingerprint>,
    /// Capital island of the last successful pass (live scan or embedded).
    capital_island: Option<CityIsland>,
    // Identity survives a failed fingerprint or scan; it is never inferred from the fixed capital id.
    capital_root: Option<String>,
    /// `(canonical path, fingerprint)` of the capital's last live scan.
    capital_fingerprint: Option<(String, RepoFingerprint)>,
}

/// Shared runtime of the city-archipelago map: keeps the latest published
/// snapshot, per-repository fingerprints, and a single-flight guard around
/// `spawn_blocking` recomputes. [`GetCityMap`](HiveObservationControlRequest::GetCityMap)
/// never blocks on the file system: it clones the last valid snapshot or
/// answers with the instant offline one on a cold start.
struct CityMapRuntime {
    shared: Arc<std::sync::Mutex<CityMapShared>>,
    published: Arc<RwLock<Option<Arc<HiveCityMapSnapshot>>>>,
    /// Wakes the maintenance loop right after a settings change.
    wake: Arc<tokio::sync::Notify>,
}

impl Clone for CityMapRuntime {
    fn clone(&self) -> Self {
        Self {
            shared: Arc::clone(&self.shared),
            published: Arc::clone(&self.published),
            wake: Arc::clone(&self.wake),
        }
    }
}

impl Default for CityMapRuntime {
    fn default() -> Self {
        Self::new()
    }
}

impl CityMapRuntime {
    fn new() -> Self {
        Self {
            shared: Arc::new(std::sync::Mutex::new(CityMapShared::default())),
            published: Arc::new(RwLock::new(None)),
            wake: Arc::new(tokio::sync::Notify::new()),
        }
    }

    /// Returns the last published snapshot without touching the file system;
    /// the instant offline snapshot (embedded capital only) on a cold start.
    fn current(&self, now_ms: i64) -> Arc<HiveCityMapSnapshot> {
        match self.published.read() {
            Ok(guard) => match guard.as_ref() {
                Some(snapshot) => Arc::clone(snapshot),
                None => Arc::new(offline_snapshot(now_ms)),
            },
            Err(_) => Arc::new(offline_snapshot(now_ms)),
        }
    }

    /// Queues a recompute with the given settings projection. At most one
    /// `spawn_blocking` worker runs; a request during an active scan is
    /// coalesced into serial repeat passes (never a second worker).
    fn request_rebuild(&self, job: CityMapJob) {
        match self.shared.lock() {
            Ok(mut shared) => {
                shared.job = Some(job);
                if shared.recomputing {
                    return;
                }
                shared.recomputing = true;
            }
            Err(_) => return,
        }
        let this = self.clone();
        tokio::task::spawn_blocking(move || CityMapRuntime::worker(this));
    }

    /// Wakes the maintenance loop (settings changed on the shell side).
    fn kick(&self) {
        self.wake.notify_one();
    }

    /// Waits for a kick or the idle poll delay; returns `true` on a kick.
    async fn idle_wait(&self, idle_poll: Duration) -> bool {
        let wake = Arc::clone(&self.wake);
        tokio::select! {
            _ = wake.notified() => true,
            _ = tokio::time::sleep(idle_poll) => false,
        }
    }

    /// Single-flight recompute worker: drains the queued job and, when a
    /// rescan was requested meanwhile, repeats exactly once.
    fn worker(this: CityMapRuntime) {
        loop {
            enum Step {
                Run(CityMapJob),
                Done,
            }
            let step = match this.shared.lock() {
                Ok(mut shared) => match shared.job.take() {
                    Some(job) => Step::Run(job),
                    None => {
                        shared.recomputing = false;
                        Step::Done
                    }
                },
                Err(_) => return,
            };
            match step {
                Step::Run(job) => {
                    if let Err(error) = run_city_map_job(&this, &job) {
                        tracing::warn!(error = %error, "city map recompute failed");
                    }
                }
                Step::Done => return,
            }
        }
    }
}

/// Last-segment name of a canonical path (the island display name).
fn last_path_segment(canonical: &str) -> String {
    canonical.rsplit('/').next().unwrap_or(canonical).to_owned()
}

/// Rescans the first watched project and preserves scan failures as unavailable.
fn rescan_capital(path: &str, total_deadline: Instant) -> CityIsland {
    let remaining = total_deadline.saturating_duration_since(Instant::now());
    if remaining.is_zero() {
        return unavailable_island(
            CAPITAL_ISLAND_ID.to_owned(),
            last_path_segment(&canonical_path_string(path)),
            CityIslandRole::Capital,
            CityIslandUnavailableReason::ScanTimeout,
        );
    }
    let deadline = Instant::now() + remaining.min(MAX_REPO_SCAN_DURATION);
    match scan_island(
        Path::new(path),
        CAPITAL_ISLAND_ID.to_owned(),
        &last_path_segment(&canonical_path_string(path)),
        CityIslandRole::Capital,
        Some(deadline),
    ) {
        Ok(island) => island,
        Err(reason) => {
            tracing::warn!(
                reason = ?reason,
                "city map: capital scan failed"
            );
            unavailable_island(
                CAPITAL_ISLAND_ID.to_owned(),
                last_path_segment(&canonical_path_string(path)),
                CityIslandRole::Capital,
                reason,
            )
        }
    }
}

/// Chooses the capital island to publish after a failed rescan.
///
/// A transient timeout keeps the last ready city so a slow or briefly busy
/// disk does not blank the map; every structural failure (missing, unreadable
/// or invalid repository) still surfaces its own reason.
fn capital_after_failed_scan(scanned: CityIsland, previous: Option<&CityIsland>) -> CityIsland {
    if scanned.reason == Some(CityIslandUnavailableReason::ScanTimeout) {
        if let Some(previous) = previous.filter(|island| {
            island.source == CityIslandSource::LiveWorkspace
                && (matches!(
                    island.status,
                    CityIslandStatus::Ready | CityIslandStatus::Stale
                ) || (scanned.status == CityIslandStatus::Unavailable
                    && island.status == CityIslandStatus::Partial))
        }) {
            let mut retained = previous.clone();
            retained.status = CityIslandStatus::Stale;
            retained.reason = Some(CityIslandUnavailableReason::ScanTimeout);
            return prepare_island(retained);
        }
    }
    scanned
}

// A fingerprint is only a cache hint. Leave most of the scan budget for the
// actual map, and never cache a timeout/oversized traversal as a valid signature.
fn bounded_city_fingerprint(path: &Path, total_deadline: Instant) -> Option<RepoFingerprint> {
    let remaining = total_deadline.saturating_duration_since(Instant::now());
    if remaining.is_zero() {
        return None;
    }
    let deadline = Instant::now() + remaining.min(MAX_REPO_SCAN_DURATION / 4);
    repository_fingerprint_with_deadline(path, Some(deadline)).ok()
}

/// Computes one maintenance pass: per-repository fingerprint comparison, a
/// bounded rescan of the changed repositories only, and a conditional publish
/// (a pass with an unchanged revision set keeps the previous snapshot
/// instance, including its `generated_at_ms`).
fn run_city_map_job(runtime: &CityMapRuntime, job: &CityMapJob) -> Result<(), String> {
    let total_deadline = Instant::now() + MAX_TOTAL_SCAN_DURATION;
    let (
        prev_satellites,
        prev_fingerprints,
        prev_capital,
        prev_capital_fingerprint,
        prev_capital_root,
    ) = {
        match runtime.shared.lock() {
            Ok(shared) => (
                shared.satellites.clone(),
                shared.fingerprints.clone(),
                shared.capital_island.clone(),
                shared.capital_fingerprint.clone(),
                shared.capital_root.clone(),
            ),
            Err(_) => return Err("city map state lock poisoned".to_owned()),
        }
    };

    // --- Capital: live scan of the first watched repository, or the
    // embedded manifest when no repository is registered (mirrors the guard
    // of `build_archipelago_with_budgets`).
    let capital_path = job
        .watched_repositories
        .first()
        .map(|path| path.trim())
        .filter(|path| !path.is_empty());
    let mut satellite_cache: BTreeMap<String, CityIsland> = BTreeMap::new();
    let mut capital_fingerprint_entry: Option<(String, RepoFingerprint)> = None;
    let capital_root = capital_path.map(resolve_repo_root);
    let capital = match (capital_path, capital_root.as_ref()) {
        (Some(path), Some(key)) => {
            let same_workspace = prev_capital_root.as_ref() == Some(key);
            let fresh_fingerprint = bounded_city_fingerprint(Path::new(path), total_deadline);
            let reusable = same_workspace
                && matches!(
                    (fresh_fingerprint.as_ref(), prev_capital_fingerprint.as_ref(), prev_capital.as_ref()),
                    (Some(fingerprint), Some((prev_key, prev_fp)), Some(island))
                        if prev_key == key && prev_fp == fingerprint
                            && island.status == CityIslandStatus::Ready
                            && island.source == CityIslandSource::LiveWorkspace
                );
            let island = if reusable {
                capital_fingerprint_entry = fresh_fingerprint.map(|fp| (key.clone(), fp));
                prev_capital
                    .clone()
                    .unwrap_or_else(|| rescan_capital(path, total_deadline))
            } else {
                let scanned = rescan_capital(path, total_deadline);
                if scanned.status == CityIslandStatus::Ready {
                    // Signature must bracket the scan, not describe an older cached map.
                    if let Some(before) = fresh_fingerprint {
                        if bounded_city_fingerprint(Path::new(path), total_deadline).as_ref()
                            == Some(&before)
                        {
                            capital_fingerprint_entry = Some((key.clone(), before));
                        }
                    }
                    scanned
                } else {
                    capital_after_failed_scan(
                        scanned,
                        prev_capital.as_ref().filter(|_| same_workspace),
                    )
                }
            };
            bind_island_to_workspace(island, path)
        }
        _ => embedded_capital_island(),
    };

    // --- Satellites: canonical identity, bounded rescan of changed repos.
    // The capital already renders the first watched repository: a later
    // repository pointing at the same directory must not duplicate it as a
    // second city.
    let capital_canonical = capital_path.map(resolve_repo_root);
    let mut entries: Vec<(String, String, PathBuf, String)> = Vec::new();
    let mut seen: BTreeSet<String> = BTreeSet::new();
    for raw in &job.watched_repositories {
        let canonical = resolve_repo_root(raw);
        if canonical.is_empty()
            || Some(canonical.as_str()) == capital_canonical.as_deref()
            || !seen.insert(canonical.clone())
        {
            continue;
        }
        entries.push((
            satellite_id_for(&canonical),
            last_path_segment(&canonical),
            PathBuf::from(canonical),
            raw.clone(),
        ));
    }
    entries.sort_by(|a, b| (a.0.as_str(), a.1.as_str()).cmp(&(b.0.as_str(), b.1.as_str())));
    entries.truncate(MAX_SATELLITES);

    let mut satellites: Vec<CityIsland> = Vec::with_capacity(entries.len());
    let mut published_fingerprints: BTreeMap<String, RepoFingerprint> = BTreeMap::new();
    for (id, name, root, workspace_ref) in entries {
        let canonical = root.to_string_lossy().into_owned();
        let fingerprint = bounded_city_fingerprint(&root, total_deadline);
        let previous = prev_satellites.get(&id);
        let reusable = fingerprint
            .as_ref()
            .is_some_and(|fp| prev_fingerprints.get(&canonical) == Some(fp))
            && previous.is_some_and(|island| island.status == CityIslandStatus::Ready);
        let island = if reusable {
            if let Some(fp) = fingerprint {
                published_fingerprints.insert(canonical.clone(), fp);
            }
            previous.cloned().unwrap_or_else(|| {
                unavailable_island(
                    id.clone(),
                    name.clone(),
                    CityIslandRole::Satellite,
                    CityIslandUnavailableReason::ScanTimeout,
                )
            })
        } else {
            let remaining = total_deadline.saturating_duration_since(Instant::now());
            let scanned = if remaining.is_zero() {
                unavailable_island(
                    id.clone(),
                    name.clone(),
                    CityIslandRole::Satellite,
                    CityIslandUnavailableReason::ScanTimeout,
                )
            } else {
                let deadline = Instant::now() + remaining.min(MAX_REPO_SCAN_DURATION);
                match scan_island(
                    &root,
                    id.clone(),
                    &name,
                    CityIslandRole::Satellite,
                    Some(deadline),
                ) {
                    Ok(island) => island,
                    Err(reason) => unavailable_island(
                        id.clone(),
                        name.clone(),
                        CityIslandRole::Satellite,
                        reason,
                    ),
                }
            };
            if scanned.status == CityIslandStatus::Ready {
                if let Some(before) = fingerprint {
                    if bounded_city_fingerprint(&root, total_deadline).as_ref() == Some(&before) {
                        published_fingerprints.insert(canonical.clone(), before);
                    }
                }
                scanned
            } else {
                // Failed/partial results are never blessed with a fresh signature.
                capital_after_failed_scan(scanned, previous)
            }
        };
        let island = bind_island_to_workspace(island, &workspace_ref);
        satellite_cache.insert(id.clone(), island.clone());
        satellites.push(island);
    }

    // A settings change supersedes this pass. A queued identical refresh may
    // still reuse the current result; a different project set must not publish.
    if runtime
        .shared
        .lock()
        .map_err(|_| "city map state lock poisoned".to_owned())?
        .job
        .as_ref()
        .is_some_and(|pending| pending.watched_repositories != job.watched_repositories)
    {
        return Ok(());
    }

    // --- Cache-hit fast path: identical revision set keeps the old snapshot.
    {
        let published = match runtime.published.read() {
            Ok(guard) => guard,
            Err(_) => return Err("city map published lock poisoned".to_owned()),
        };
        if let Some(prev_snapshot) = published.as_ref() {
            let same_capital = prev_snapshot.capital.revision_hash == capital.revision_hash
                && prev_snapshot.capital.source == capital.source;
            let same_satellites =
                prev_snapshot.satellites.len() == satellites.len()
                    && prev_snapshot.satellites.iter().zip(satellites.iter()).all(
                        |(prev, next)| {
                            prev.id == next.id && prev.revision_hash == next.revision_hash
                        },
                    );
            if same_capital && same_satellites {
                if let Ok(mut shared) = runtime.shared.lock() {
                    shared.fingerprints = published_fingerprints;
                    shared.satellites = satellite_cache;
                    shared.capital_island = Some(capital);
                    shared.capital_fingerprint = capital_fingerprint_entry;
                    shared.capital_root = capital_root;
                }
                return Ok(());
            }
        }
    }

    // --- Publish the fresh snapshot.
    let snapshot = Arc::new(assemble_snapshot(capital, satellites, job.now_ms));
    match runtime.published.write() {
        Ok(mut guard) => *guard = Some(Arc::clone(&snapshot)),
        Err(_) => return Err("city map published lock poisoned".to_owned()),
    }
    if let Ok(mut shared) = runtime.shared.lock() {
        shared.fingerprints = published_fingerprints;
        shared.satellites = satellite_cache;
        shared.capital_island = Some(snapshot.capital.clone());
        shared.capital_fingerprint = capital_fingerprint_entry;
        shared.capital_root = capital_root;
    }
    tracing::info!(
        revision = %snapshot.revision_hash,
        satellites = snapshot.satellites.len(),
        "city map snapshot published"
    );
    Ok(())
}

/// Maintenance loop of the city map: fetches Hive settings from Core at the
/// local observation cadence (plus kicks from `NotifySettingsChanged`), and
/// recomputes the archipelago in a bounded background worker.
async fn run_city_map_maintenance(
    city_map: CityMapRuntime,
    honeycomb: HoneycombRuntime,
    journal: Arc<dyn HiveJournalProvider>,
    gateway_config: Option<ModelGatewayConfig>,
    daemon: HiveObservationDaemon,
) {
    loop {
        let state = match build_hive_state_snapshot_in_daemon(
            journal.as_ref(),
            gateway_config.as_ref(),
            &daemon,
        )
        .await
        {
            Ok(state) => state,
            Err(error) => {
                tracing::warn!(%error, "skipping city maintenance without Hive settings");
                let retry = evohime_hive::settings::DEFAULT_LOCAL_OBSERVATION_INTERVAL_SECS;
                city_map.idle_wait(Duration::from_secs(retry)).await;
                continue;
            }
        };
        let settings = snapshot_to_settings(&state);
        let now_ms = unix_now_ms();
        let idle_poll = Duration::from_secs(settings.local_observation_interval_secs.max(1));
        honeycomb.sync_maintenance(&state, &settings, now_ms);
        let job = CityMapJob {
            // Use the registered project reference for the public correlation
            // key, even if the watched list uses an equivalent path alias.
            watched_repositories: settings
                .watched_repositories
                .iter()
                .map(|watched| {
                    settings
                        .projects
                        .iter()
                        .find(|project| {
                            evohime_hive::settings::paths_refer_to_same_repo(&project.path, watched)
                        })
                        .map(|project| project.path.clone())
                        .unwrap_or_else(|| watched.clone())
                })
                .collect(),
            now_ms,
        };
        city_map.request_rebuild(job);
        // A kick shortens the wait: settings just changed on the shell side.
        if city_map.idle_wait(idle_poll).await {
            continue;
        }
    }
}

/// Current Unix time in milliseconds; `0` if the clock is before the epoch.
fn unix_now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|delta| i64::try_from(delta.as_millis()).unwrap_or(i64::MAX))
        .unwrap_or(0)
}

#[tokio::main]
async fn main() -> ExitCode {
    init_tracing();
    tracing::info!("evohime-hive-daemon starting");
    let file_telemetry = FileHiveTelemetrySink::open_default();

    let has_hive_key = std::env::var("HIVE_API_KEY")
        .map(|value| !value.trim().is_empty())
        .unwrap_or(false)
        || std::env::var("HIVE_API_KEYS_JSON")
            .map(|value| !value.trim().is_empty() && value.trim() != "{}")
            .unwrap_or(false);
    let has_fallback_key = std::env::var("HIVE_FALLBACK_API_KEY")
        .map(|value| !value.trim().is_empty())
        .unwrap_or(false)
        || std::env::var("HIVE_FALLBACK_API_KEYS_JSON")
            .map(|value| !value.trim().is_empty() && value.trim() != "{}")
            .unwrap_or(false);
    if !has_hive_key {
        tracing::info!(
            "HIVE_API_KEY is not set; continuing in case a local Hive provider (e.g. ollama) is configured"
        );
    }
    if !has_fallback_key {
        tracing::warn!("HIVE_FALLBACK_API_KEY is not set; continuing without fallback key");
    }

    let mut client_opt = None;
    for attempt in 1..=24 {
        match CoreIpcClient::connect().await {
            Ok(client) => {
                client_opt = Some(Arc::new(client));
                break;
            }
            Err(error) => {
                tracing::warn!(attempt, error = %error, "failed to connect to Core IPC; retrying");
                if attempt < 24 {
                    tokio::time::sleep(std::time::Duration::from_millis(500)).await;
                }
            }
        }
    }
    let Some(client) = client_opt else {
        tracing::error!("failed to connect to Core IPC after retries; exiting");
        if let Some(sink) = file_telemetry.as_ref() {
            sink.log_event(
                "error",
                "hive.connect_failed",
                serde_json::json!({ "reason": "core_ipc_unavailable" }),
            );
        }
        return ExitCode::FAILURE;
    };

    let journal: Arc<dyn HiveJournalProvider> =
        Arc::new(RealIpcJournalProvider::new(Arc::clone(&client)));
    let coordinator: Arc<dyn HiveCoordinator> = Arc::new(IpcCoordinator {
        client: Arc::clone(&client),
        journal: Arc::clone(&journal),
    });
    let workspace_provider: Arc<dyn WorkspaceProvider> = Arc::new(IpcWorkspaceProvider::new());

    let mut settings = match journal.load_hive_settings_json().await {
        Ok(Some(value)) => match serde_json::from_value::<HiveSettings>(value) {
            Ok(settings) => settings,
            Err(error) => {
                tracing::error!(error = %error, "failed to deserialize HiveSettings from Core IPC");
                return ExitCode::FAILURE;
            }
        },
        Ok(None) => HiveSettings::default(),
        Err(error) => {
            tracing::error!(error = %error, "failed to load HiveSettings from Core IPC");
            return ExitCode::FAILURE;
        }
    };
    if settings.proactive_evolution_enabled {
        settings.proactive_evolution_enabled = false;
        if let Err(error) = client
            .set_hive_setting("proactive_evolution_enabled", "false")
            .await
        {
            tracing::warn!(error = %error, "failed to reset proactive_evolution_enabled on startup");
        }
    }

    tracing::info!(
        watched_repositories = settings.watched_repositories.len(),
        "connected to Core IPC and loaded HiveSettings"
    );

    let reconciled_hive_children =
        evohime_hive::observation::reconcile_stale_hive_children_on_startup(journal.as_ref()).await;
    if reconciled_hive_children > 0 {
        tracing::info!(
            reconciled = reconciled_hive_children,
            "reconciled stale hive child projections on startup"
        );
    }
    for repo in &settings.watched_repositories {
        let pruned =
            evohime_hive::worktree::prune_clean_worktrees_on_startup(Path::new(repo)).await;
        if pruned > 0 {
            tracing::info!(
                repo = %repo,
                pruned,
                "pruned stale clean hive worktrees on startup"
            );
        }
    }

    let gateway_config = match ModelGatewayConfig::from_env() {
        Ok(config) => Some(config),
        Err(error) => {
            tracing::warn!(error = %error, "failed to load ModelGatewayConfig from env; starting without gateway config");
            None
        }
    };

    let telemetry: Option<Arc<dyn HiveTelemetrySink>> = file_telemetry
        .as_ref()
        .map(|sink| Arc::clone(sink) as Arc<dyn HiveTelemetrySink>);
    let maintenance_journal = Arc::clone(&journal);
    let maintenance_gateway_config = gateway_config.clone();
    let control_journal = Arc::clone(&journal);
    let control_gateway_config = gateway_config.clone();
    let honeycomb_runtime = HoneycombRuntime::open_default(&settings.watched_repositories);
    let survey_store: Option<Arc<dyn ProjectSurveyStore>> =
        Some(Arc::new(honeycomb_runtime.clone()));
    let daemon = HiveObservationDaemon::start(
        journal,
        gateway_config,
        workspace_provider,
        coordinator,
        survey_store,
        telemetry,
    );
    let control_daemon = daemon.clone();
    let city_map_runtime = CityMapRuntime::new();
    let control_city_map = city_map_runtime.clone();
    let control_honeycomb = honeycomb_runtime.clone();
    let control_ctx = ControlServerContext {
        daemon: control_daemon,
        city_map: control_city_map,
        honeycomb: control_honeycomb,
        journal: control_journal,
        gateway_config: control_gateway_config,
    };
    let control_task = tokio::spawn(async move {
        if let Err(error) = run_observation_control_server(control_ctx).await {
            tracing::error!(error = %error, "observation control IPC server stopped");
        }
    });
    // Bounded background maintenance of the city-archipelago map (plan 199.2) and Honeycomb engine (plan 200).
    let city_map_maintenance = tokio::spawn(run_city_map_maintenance(
        city_map_runtime.clone(),
        honeycomb_runtime.clone(),
        maintenance_journal,
        maintenance_gateway_config,
        daemon.clone(),
    ));
    let status = daemon.status();
    tracing::info!(
        status = %status.status,
        enabled = status.enabled,
        "evohime-hive-daemon started"
    );
    if let Some(sink) = file_telemetry.as_ref() {
        sink.log_event(
            "info",
            "hive.daemon_started",
            serde_json::json!({
                "status": status.status,
                "enabled": status.enabled,
                "has_hive_key": has_hive_key,
                "has_fallback_key": has_fallback_key,
                "proactive_evolution_enabled": settings.proactive_evolution_enabled,
            }),
        );
    }

    if let Err(error) = tokio::signal::ctrl_c().await {
        tracing::warn!(error = %error, "failed to listen for ctrl-c signal");
    }

    control_task.abort();
    city_map_maintenance.abort();
    daemon.shutdown();
    ExitCode::SUCCESS
}

#[derive(Clone)]
struct HoneycombRuntime {
    engine: Arc<std::sync::Mutex<evohime_hive::honeycomb_engine::HoneycombEngine>>,
}

impl Default for HoneycombRuntime {
    fn default() -> Self {
        Self::in_memory(&[])
    }
}

impl HoneycombRuntime {
    fn open_default(watched_repositories: &[String]) -> Self {
        let base_dir = std::env::var_os("EVOHIME_DATA_DIR")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .or_else(|| {
                std::env::var_os("LOCALAPPDATA")
                    .filter(|v| !v.is_empty())
                    .map(|root| PathBuf::from(root).join("EvoHime"))
            });
        if let Some(dir) = base_dir {
            let db_path = dir.join("hive.db");
            if let Ok(db) = evohime_hive::honeycomb_db::HiveDatabase::open(&db_path) {
                if let Ok(engine) =
                    evohime_hive::honeycomb_engine::HoneycombEngine::open(db, watched_repositories)
                {
                    return Self {
                        engine: Arc::new(std::sync::Mutex::new(engine)),
                    };
                }
            }
        }
        Self::in_memory(watched_repositories)
    }

    fn in_memory(watched_repositories: &[String]) -> Self {
        let db = match evohime_hive::honeycomb_db::HiveDatabase::open_in_memory() {
            Ok(db) => db,
            Err(_) => {
                let fallback = std::env::temp_dir().join("evohime-hive-fallback.db");
                #[allow(clippy::expect_used)]
                evohime_hive::honeycomb_db::HiveDatabase::open(&fallback).expect("temp hive db")
            }
        };
        #[allow(clippy::expect_used)]
        let engine =
            evohime_hive::honeycomb_engine::HoneycombEngine::open(db, watched_repositories)
                .expect("in-memory honeycomb engine");
        Self {
            engine: Arc::new(std::sync::Mutex::new(engine)),
        }
    }

    fn snapshot_world(
        &self,
        force_pause: bool,
    ) -> Option<evohime_hive_contract::honeycomb::HoneycombWorldState> {
        let mut guard = self.engine.lock().ok()?;
        if force_pause {
            let _ = guard.set_active_mode(false, false, false);
            guard.sync_pause_clock(unix_now_ms());
        }
        Some(guard.world().clone())
    }

    fn delta_since(
        &self,
        from_revision: u64,
    ) -> Option<evohime_hive_contract::honeycomb::HoneycombWorldDelta> {
        let guard = self.engine.lock().ok()?;
        let mut delta = guard.database().read_delta_since(from_revision, 256).ok()?;
        delta.paused = Some(guard.world().paused);
        delta.queen_working = Some(guard.world().queen_working);
        Some(delta)
    }

    fn dispatch_for_delegation(
        &self,
        role: &str,
        topic: &str,
        now_ms: i64,
    ) -> Option<evohime_hive_contract::honeycomb::HoneycombTripStatus> {
        let mut guard = self.engine.lock().ok()?;
        guard.dispatch_for_delegation(role, topic, now_ms).ok()
    }

    fn scoped_city_id(
        world: &evohime_hive_contract::honeycomb::HoneycombWorldState,
        project_path: &str,
    ) -> Option<String> {
        let target = scoped_visual_path_identity(project_path)?;
        let mut cities = world.cities.iter().filter(|city| {
            scoped_visual_path_identity(&city.project_path).as_ref() == Some(&target)
        });
        let city = cities.next()?;
        cities.next().is_none().then(|| city.id.clone())
    }

    fn dispatch_scoped_delegation(
        &self,
        project_id: &str,
        project_path: &str,
        task_id: &str,
        role: &str,
        topic: &str,
        now_ms: i64,
    ) -> Option<evohime_hive_contract::honeycomb::HoneycombTripStatus> {
        let mut guard = self.engine.lock().ok()?;
        let city = Self::scoped_city_id(guard.world(), project_path)?;
        guard
            .dispatch_scoped_delegation(project_id, &city, task_id, role, topic, now_ms)
            .ok()
    }

    fn complete_scoped_delegation(
        &self,
        project_id: &str,
        project_path: &str,
        task_id: &str,
        role: &str,
        now_ms: i64,
    ) -> Option<evohime_hive_contract::honeycomb::HoneycombTripStatus> {
        let mut guard = self.engine.lock().ok()?;
        let city = Self::scoped_city_id(guard.world(), project_path)?;
        guard
            .complete_scoped_delegation(project_id, &city, task_id, role, now_ms)
            .ok()
    }

    #[allow(clippy::too_many_arguments)]
    fn dispatch_scoped_file_access(
        &self,
        project_id: &str,
        project_path: &str,
        task_id: &str,
        role: &str,
        file_path: &str,
        access_kind: &str,
        now_ms: i64,
    ) -> Option<evohime_hive_contract::honeycomb::HoneycombTripStatus> {
        let file_path = evohime_hive_contract::control::normalized_scoped_visual_file_path(
            file_path,
            access_kind,
        )?;
        let mut guard = self.engine.lock().ok()?;
        let city = Self::scoped_city_id(guard.world(), project_path)?;
        guard
            .dispatch_scoped_file_access(
                project_id,
                &city,
                task_id,
                role,
                &file_path,
                access_kind,
                now_ms,
            )
            .ok()
    }

    fn poll_trip_arrival(
        &self,
        trip_id: &str,
        now_ms: i64,
    ) -> Option<evohime_hive_contract::honeycomb::HoneycombTripStatus> {
        let mut guard = self.engine.lock().ok()?;
        Some(guard.poll_trip_arrival(trip_id, now_ms))
    }

    fn complete_delegation(
        &self,
        role: &str,
        topic: &str,
        now_ms: i64,
    ) -> Option<evohime_hive_contract::honeycomb::HoneycombTripStatus> {
        let mut guard = self.engine.lock().ok()?;
        guard.complete_delegation(role, topic, now_ms).ok()
    }

    fn dispatch_file_access(
        &self,
        role: &str,
        topic: &str,
        file_path: &str,
        access_kind: &str,
        now_ms: i64,
    ) -> Option<evohime_hive_contract::honeycomb::HoneycombTripStatus> {
        let mut guard = self.engine.lock().ok()?;
        guard
            .dispatch_file_access(role, topic, file_path, access_kind, now_ms)
            .ok()
    }

    fn sync_maintenance(&self, state: &HiveStateSnapshot, settings: &HiveSettings, now_ms: i64) {
        let Ok(mut guard) = self.engine.lock() else {
            return;
        };
        let _ = guard.sync_projects(&settings.watched_repositories);
        let (hive_active, waiting_for_limits, queen_working) = resolve_honeycomb_mode(state);
        let _ = guard.set_active_mode(hive_active, waiting_for_limits, queen_working);
        guard.set_worker_sector_capacity_limit(settings.max_parallel_subagents);
        guard.sync_pause_clock(now_ms);
        guard.sweep_arrived_trips(now_ms);

        // Build city modules from registered checkouts even while the
        // background observer sleeps. File-access trips need these modules,
        // and foreground child work does not have to overlap with a Survey.
        // `remodel_city_from_checkout` applies its own five-minute cooldown.
        let mut project_paths: Vec<(String, PathBuf)> = Vec::new();
        let mut seen_paths: Vec<String> = Vec::new();
        for repo in &settings.watched_repositories {
            let trimmed = repo.trim();
            if trimmed.is_empty()
                || seen_paths.iter().any(|existing| {
                    evohime_hive::settings::paths_refer_to_same_repo(existing, trimmed)
                })
            {
                continue;
            }
            seen_paths.push(trimmed.to_string());
            project_paths.push((
                format!("city-repo-{}", project_paths.len()),
                PathBuf::from(trimmed),
            ));
        }
        // Modern visual scope uses the same canonical registered project
        // resolution as the scoped IPC path, never a repository list index.
        let project_id_to_city: std::collections::HashMap<String, String> = settings
            .projects()
            .iter()
            .filter_map(|project| {
                let path = scoped_visual_project_path_from_settings(settings, &project.project_id)?;
                let city = Self::scoped_city_id(guard.world(), &path)?;
                Some((project.project_id.clone(), city))
            })
            .collect();
        for (city_id, path) in &project_paths {
            let project_id = settings.projects().iter().find(|project| {
                evohime_hive::settings::paths_refer_to_same_repo(
                    &path.to_string_lossy(),
                    &project.path,
                )
            });
            let blueprint = project_id
                .and_then(|project| {
                    guard
                        .database()
                        .load_project_survey_by_id(&project.project_id)
                        .ok()
                        .flatten()
                })
                .and_then(|record| parse_hive_city_blueprint(&record.summary));
            let _ = guard.remodel_city_from_checkout_with_blueprint(
                city_id,
                path,
                now_ms,
                blueprint.as_ref(),
            );
        }

        if hive_active && !waiting_for_limits {
            let active_city_ids: std::collections::BTreeSet<String> = state
                .projects
                .iter()
                .filter(|project| {
                    project.queen.status == evohime_hive_contract::state::HIVE_QUEEN_ACTIVE
                        || project.active_agents_count > 0
                })
                .filter_map(|project| project_id_to_city.get(&project.project_id).cloned())
                .collect();
            if !state.projects.is_empty() {
                let _ = guard.set_cities_queen_working(&active_city_ids);
            }

            let mut scoped_keep = std::collections::BTreeSet::new();
            let mut legacy_primary_keep = Vec::new();
            let primary = guard.world().primary_city_id.clone();
            for agent in &state.active_agents {
                if agent
                    .current_action
                    .trim()
                    .eq_ignore_ascii_case("completed")
                {
                    continue;
                }
                let target = match agent.project_id.as_deref() {
                    Some(project_id) => project_id_to_city.get(project_id).cloned(),
                    None => None,
                };
                if evohime_hive::honeycomb_engine::is_modern_visual_task_id(&agent.id)
                    || agent.id.chars().count() >= 128
                {
                    // This is a task snapshot, not evidence of a dispatched
                    // vehicle. A modern child is shown by the UI snapshot even
                    // if its scoped IPC was lost. Never synthesize a legacy
                    // relay or primary fallback on maintenance. A full-size
                    // bounded snapshot ID may itself be a clipped modern ID;
                    // retain it only as snapshot data, never legacy synthesis.
                    if let Some(city_id) = target {
                        scoped_keep.insert((city_id, agent.id.clone()));
                    }
                    continue;
                }

                // Preserve explicit unscoped legacy behavior; a declared but
                // unresolved project must never create a primary-city route.
                let Some(target_city) =
                    target.or_else(|| agent.project_id.is_none().then(|| primary.clone()))
                else {
                    continue;
                };
                let stage = evohime_hive::honeycomb_engine::relay_stage_for_role_slug(&agent.role);
                let topic = agent
                    .display_name
                    .as_deref()
                    .map(str::trim)
                    .filter(|name| !name.is_empty())
                    .unwrap_or(agent.role.as_str());
                if !guard.has_legacy_agent_in_city(&target_city, &agent.role, topic) {
                    let _ = guard.dispatch_relay_step_for_role_in_city(
                        &target_city,
                        &agent.role,
                        stage,
                        topic,
                        None,
                        now_ms,
                    );
                }
                if target_city == primary {
                    legacy_primary_keep.push((agent.role.clone(), topic.to_owned()));
                }
            }

            // Modern nodes retire by exact task/city and actual trip; legacy
            // primary retirement keeps only explicit legacy primary matches.
            let ttl = evohime_hive::honeycomb_engine::AGENT_IDLE_RETIRE_TTL_MS;
            if let Ok(stale) = guard.stale_scoped_idle_agent_ids(&scoped_keep, now_ms, ttl) {
                for agent_id in stale {
                    let _ = guard.retire_agent(&agent_id, now_ms);
                }
            }
            for agent_id in guard.stale_idle_agent_ids(&legacy_primary_keep, now_ms, ttl) {
                let _ = guard.retire_agent(&agent_id, now_ms);
            }
        }
    }
}

impl ProjectSurveyStore for HoneycombRuntime {
    fn load(&self, workspace_path: &str) -> Result<Option<ProjectSurveyRecord>, String> {
        let guard = self
            .engine
            .lock()
            .map_err(|_| "hive_survey_store_lock_poisoned".to_owned())?;
        guard
            .database()
            .load_project_survey(workspace_path)
            .map_err(|error| error.to_string())
    }

    fn load_by_project(&self, project_id: &str) -> Result<Option<ProjectSurveyRecord>, String> {
        let guard = self
            .engine
            .lock()
            .map_err(|_| "hive_survey_store_lock_poisoned".to_owned())?;
        guard
            .database()
            .load_project_survey_by_id(project_id)
            .map_err(|error| error.to_string())
    }

    fn save(&self, record: &ProjectSurveyRecord) -> Result<(), String> {
        let mut guard = self
            .engine
            .lock()
            .map_err(|_| "hive_survey_store_lock_poisoned".to_owned())?;
        let blueprint = parse_hive_city_blueprint(&record.summary)
            .ok_or_else(|| "survey city blueprint is missing or invalid".to_owned())?;
        let city_id = guard
            .world()
            .cities
            .iter()
            .find(|city| {
                evohime_hive::settings::paths_refer_to_same_repo(
                    &city.project_path,
                    &record.workspace_path,
                )
            })
            .map(|city| city.id.clone())
            .ok_or_else(|| "survey project has no registered Honeycomb city".to_owned())?;
        let _ = guard
            .remodel_city_from_checkout_with_blueprint(
                &city_id,
                Path::new(&record.workspace_path),
                record.updated_at_ms,
                Some(&blueprint),
            )
            .map_err(|error| error.to_string())?;
        let city = guard
            .world()
            .cities
            .iter()
            .find(|city| city.id == city_id)
            .ok_or_else(|| "survey project city disappeared during build".to_owned())?;
        if !city_matches_survey_blueprint(city, &blueprint, guard.worker_sector_capacity_limit()) {
            return Err("survey city blueprint has not been applied".to_owned());
        }
        guard
            .database()
            .save_project_survey(record)
            .map_err(|error| error.to_string())
    }

    fn city_is_built(&self, record: &ProjectSurveyRecord) -> Result<bool, String> {
        let Some(blueprint) = parse_hive_city_blueprint(&record.summary) else {
            return Ok(false);
        };
        let guard = self
            .engine
            .lock()
            .map_err(|_| "hive_survey_store_lock_poisoned".to_owned())?;
        Ok(guard
            .world()
            .cities
            .iter()
            .find(|city| {
                evohime_hive::settings::paths_refer_to_same_repo(
                    &city.project_path,
                    &record.workspace_path,
                )
            })
            .is_some_and(|city| {
                city_matches_survey_blueprint(
                    city,
                    &blueprint,
                    guard.worker_sector_capacity_limit(),
                )
            }))
    }
}

fn city_matches_survey_blueprint(
    city: &evohime_hive_contract::honeycomb::HoneycombCity,
    blueprint: &HiveCityBlueprint,
    worker_capacity_limit: u16,
) -> bool {
    // Compare against the same normalized paths the engine used to build
    // the city, so cosmetic model-output deviations (trailing separators,
    // Windows separators) do not fail the check.
    let Some(blueprint) = evohime_hive::city_map::normalized_blueprint_paths(blueprint) else {
        return false;
    };
    if city.modules.len() != blueprint.modules.len()
        || city.edges.len() != blueprint.edges.len()
        || city.sectors.len() < blueprint.worker_groups.len()
    {
        return false;
    }
    let modules_by_path: BTreeMap<_, _> = city
        .modules
        .iter()
        .map(|module| (canonical_path_string(&module.relative_path), module))
        .collect();
    let sectors_by_id: BTreeMap<_, _> = blueprint
        .sectors
        .iter()
        .map(|sector| (sector.id.as_str(), sector))
        .collect();
    let modules_match = blueprint.modules.iter().all(|choice| {
        let expected_path = canonical_path_string(&choice.path);
        let Some(module) = modules_by_path.get(&expected_path) else {
            return false;
        };
        let Some(sector) = sectors_by_id.get(choice.sector_id.as_str()) else {
            return false;
        };
        module.name == sanitize_blueprint_display_name(&choice.name)
            && module.kind == choice.kind.trim()
            && module.language == choice.language.trim()
            && module.sector_id == choice.sector_id
            && module.sector_label == sanitize_blueprint_display_name(&sector.label)
            && module.sector_hue == sector.accent_hue
    });
    if !modules_match {
        return false;
    }
    let worker_groups_match = blueprint.worker_groups.iter().all(|group| {
        city.sectors.iter().any(|sector| {
            sector.role == group.role_id
                && sector.label == sanitize_blueprint_display_name(&group.label)
                && sector.capacity == group.capacity.min(worker_capacity_limit)
        })
    });
    if !worker_groups_match {
        return false;
    }
    // The engine embeds the original path in IDs, including case on Windows.
    let expected_edges: BTreeSet<(String, String, String)> = blueprint
        .edges
        .iter()
        .map(|edge| {
            (
                format!("{}:mod:{}", city.id, edge.from),
                format!("{}:mod:{}", city.id, edge.to),
                edge.kind.clone(),
            )
        })
        .collect();
    let actual_edges: BTreeSet<(String, String, String)> = city
        .edges
        .iter()
        .map(|edge| (edge.from_id.clone(), edge.to_id.clone(), edge.kind.clone()))
        .collect();
    actual_edges == expected_edges
}

fn sanitize_blueprint_display_name(raw: &str) -> String {
    let value: String = raw
        .chars()
        .map(|ch| if ch.is_control() { ' ' } else { ch })
        .take(128)
        .collect();
    let trimmed = value.trim();
    if trimmed.is_empty() {
        "unnamed".to_owned()
    } else {
        trimmed.to_owned()
    }
}

/// Resolves `(hive_active, waiting_for_limits, queen_working)` for the Honeycomb engine.
/// When the Hive is turned off (`!proactive_evolution_enabled`), it stays paused with zero
/// vehicles on the roads regardless of leftover/background agent projections.
/// A sleeping observer does not park foreground work; a provider-limit wait still does.
fn resolve_honeycomb_mode(state: &HiveStateSnapshot) -> (bool, bool, bool) {
    let obs_status = state.observation_status.as_str();
    let waiting_for_limits = obs_status == evohime_hive::state::HIVE_OBSERVATION_WAITING_FOR_LIMITS;
    let observation_alive = obs_status != evohime_hive::state::HIVE_OBSERVATION_DISABLED
        && obs_status != evohime_hive::state::HIVE_OBSERVATION_SLEEPING;
    let has_active_work = state.queen.status == evohime_hive::state::HIVE_QUEEN_ACTIVE
        || !state.active_agents.is_empty();
    let hive_enabled = !waiting_for_limits && state.proactive_evolution_enabled;
    let hive_active = hive_enabled && (observation_alive || has_active_work);
    let queen_working = hive_active && has_active_work;
    (hive_active, waiting_for_limits, queen_working)
}

#[derive(Clone)]
struct ControlServerContext {
    daemon: HiveObservationDaemon,
    city_map: CityMapRuntime,
    honeycomb: HoneycombRuntime,
    journal: Arc<dyn HiveJournalProvider>,
    gateway_config: Option<ModelGatewayConfig>,
}

async fn build_hive_state_snapshot_in_daemon(
    journal: &dyn HiveJournalProvider,
    gateway_config: Option<&ModelGatewayConfig>,
    daemon: &HiveObservationDaemon,
) -> Result<HiveStateSnapshot, HiveContractError> {
    let settings = match journal.load_hive_settings_json().await? {
        Some(value) => serde_json::from_value::<HiveSettings>(value)
            .map_err(|error| HiveContractError::Serialization(error.to_string()))?,
        None => HiveSettings::default(),
    };
    let projections = evohime_hive::observation::replay_hive_projections(journal).await;
    let roles = evohime_hive::observation::persistent_agent_roles(journal).await;
    if !settings.hive_execution_backend.is_model_gateway() {
        let runtime = journal.codex_runtime_snapshot().await;
        let status = daemon.status();
        let observation = evohime_hive_contract::state::HiveObservation {
            provider: "codex_cli".into(),
            model: settings.hive_codex_model.clone().unwrap_or_default(),
            now_ms: unix_now_ms(),
            observation_status: status.status,
            next_observation_at_ms: status.next_wake_at_ms,
            ..Default::default()
        };
        let mut snapshot =
            HiveStateSnapshot::from_observation(&settings, &projections, &roles, &observation);
        if let Some(runtime) = runtime.filter(|r| {
            r.hive_execution_backend == settings.hive_execution_backend
                && r.hive_codex_model == settings.hive_codex_model
                && r.hive_codex_reasoning_effort == settings.hive_codex_reasoning_effort
        }) {
            snapshot.hive_codex_status = runtime.hive_codex_status;
            // Forward only Core-confirmed adapter metadata for this exact
            // backend/configuration. It is not a daemon-local quota or slot count.
            if runtime.limits.max_parallel_subagents == settings.max_parallel_subagents {
                snapshot.limits.codex_cli_batch_limit = runtime.limits.codex_cli_batch_limit;
                snapshot.limits.codex_cli_batch_limit_reason =
                    runtime.limits.codex_cli_batch_limit_reason;
                for project in &mut snapshot.projects {
                    project.direct_batch_ceiling = runtime
                        .projects
                        .iter()
                        .find(|confirmed| {
                            confirmed.project_id == project.project_id
                                && confirmed.path == project.path
                                && confirmed.max_parallel_subagents
                                    == project.max_parallel_subagents
                        })
                        .and_then(|confirmed| confirmed.direct_batch_ceiling);
                }
            }
            for agent in &mut snapshot.active_agents {
                agent.session = runtime
                    .active_agents
                    .iter()
                    .find(|r| r.id == agent.id)
                    .and_then(|r| r.session.clone());
            }
        }
        daemon.apply_project_survey_projection(&mut snapshot);
        return Ok(snapshot);
    }
    let adjusted_config = evohime_hive::observation::effective_hive_gateway_config(
        journal,
        gateway_config,
        &settings,
    )
    .await;
    let mut observation = evohime_hive::observation::build_hive_observation_for_hive(
        journal,
        adjusted_config.as_ref(),
        None,
        settings.hive_provider_profile.as_deref(),
        settings.hive_model.as_deref(),
        unix_now_ms(),
    )
    .await;
    let status = daemon.status();
    observation.observation_status = status.status;
    observation.next_observation_at_ms = status.next_wake_at_ms;
    let mut snapshot =
        HiveStateSnapshot::from_observation(&settings, &projections, &roles, &observation);
    daemon.apply_project_survey_projection(&mut snapshot);
    Ok(snapshot)
}

/// Existing physical directory identity. Unlike the legacy path normalizer,
/// this never merges case-distinct Linux repositories or accepts missing paths.
fn scoped_visual_path_identity(raw: &str) -> Option<PathBuf> {
    evohime_hive::honeycomb_engine::scoped_visual_path_identity(raw)
}

/// Resolve a modern visual request through fresh registered project settings.
async fn scoped_visual_project_path(
    journal: &dyn HiveJournalProvider,
    project_id: &str,
) -> Option<String> {
    let value = journal.load_hive_settings_json().await.ok()??;
    let settings = serde_json::from_value::<HiveSettings>(value).ok()?;
    scoped_visual_project_path_from_settings(&settings, project_id)
}

fn scoped_visual_project_path_from_settings(
    settings: &HiveSettings,
    project_id: &str,
) -> Option<String> {
    let mut projects = settings
        .projects()
        .iter()
        .filter(|project| project.project_id == project_id);
    let project = projects.next()?;
    let identity = scoped_visual_path_identity(&project.path)?;
    if projects.next().is_some()
        || settings
            .projects()
            .iter()
            .filter(|candidate| {
                scoped_visual_path_identity(&candidate.path).as_ref() == Some(&identity)
            })
            .count()
            != 1
    {
        return None;
    }
    Some(project.path.clone())
}

async fn handle_observation_control_connection<S>(mut stream: S, ctx: ControlServerContext)
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    let daemon = ctx.daemon;
    let city_map = ctx.city_map;
    let honeycomb = ctx.honeycomb;
    // Explicit timeouts keep a slow reader or writer from pinning a control
    // socket and from affecting other in-flight connections (each connection
    // also runs on its own tokio task).
    let payload = match tokio::time::timeout(
        OBSERVATION_CONTROL_READ_TIMEOUT,
        transport::read_frame(&mut stream),
    )
    .await
    {
        Ok(Ok(payload)) => payload,
        Ok(Err(error)) => {
            tracing::debug!(error = %error, "observation control IPC read failed");
            return;
        }
        Err(_) => {
            tracing::debug!("observation control IPC read timed out");
            return;
        }
    };
    let request = match serde_json::from_slice::<HiveObservationControlRequest>(&payload) {
        Ok(request) => request,
        // Canonical old-protocol behavior: an invalid/unknown request body is
        // answered with the `invalid_request` error frame; a new shell treats
        // it as `unavailable` while the daemon module has not caught up.
        Err(error) => {
            let error_payload = match serde_json::to_vec(&serde_json::json!({
                "error": format!("invalid_request: {error}"),
            })) {
                Ok(bytes) => bytes,
                Err(_) => return,
            };
            let _ = transport::write_frame(&mut stream, &error_payload).await;
            return;
        }
    };
    match request {
        HiveObservationControlRequest::GetCityMap => {
            // Never blocks on the file system: the last valid snapshot or the
            // instant offline one; the payload is bounded by
            // MAX_CITY_MAP_PAYLOAD_BYTES by construction.
            let snapshot = city_map.current(unix_now_ms());
            let response_bytes = match serde_json::to_vec(&*snapshot) {
                Ok(bytes) => bytes,
                Err(error) => {
                    tracing::error!(error = %error, "failed to serialize HiveCityMapSnapshot");
                    return;
                }
            };
            if let Err(error) = tokio::time::timeout(
                OBSERVATION_CONTROL_WRITE_TIMEOUT,
                transport::write_frame(&mut stream, &response_bytes),
            )
            .await
            {
                let _ = error;
                tracing::debug!("observation control IPC city-map write failed or timed out");
            }
        }
        HiveObservationControlRequest::GetHoneycombWorld => {
            let status = daemon.status();
            let force_pause = !status.enabled
                || status.status == evohime_hive::state::HIVE_OBSERVATION_WAITING_FOR_LIMITS
                || status.status == evohime_hive::state::HIVE_OBSERVATION_DISABLED
                || status.status == evohime_hive::state::HIVE_OBSERVATION_SLEEPING;
            let Some(world) = honeycomb.snapshot_world(force_pause) else {
                return;
            };
            let response_bytes = match serde_json::to_vec(&world) {
                Ok(bytes) => bytes,
                Err(error) => {
                    tracing::error!(error = %error, "failed to serialize HoneycombWorldState");
                    return;
                }
            };
            let _ = tokio::time::timeout(
                OBSERVATION_CONTROL_WRITE_TIMEOUT,
                transport::write_frame(&mut stream, &response_bytes),
            )
            .await;
        }
        HiveObservationControlRequest::GetHoneycombDelta { from_revision } => {
            let Some(delta) = honeycomb.delta_since(from_revision) else {
                return;
            };
            let response_bytes = match serde_json::to_vec(&delta) {
                Ok(bytes) => bytes,
                Err(error) => {
                    tracing::error!(error = %error, "failed to serialize HoneycombWorldDelta");
                    return;
                }
            };
            let _ = tokio::time::timeout(
                OBSERVATION_CONTROL_WRITE_TIMEOUT,
                transport::write_frame(&mut stream, &response_bytes),
            )
            .await;
        }
        HiveObservationControlRequest::DispatchAgentTask { role, topic } => {
            let Some(status) = honeycomb.dispatch_for_delegation(&role, &topic, unix_now_ms())
            else {
                return;
            };
            let response_bytes = match serde_json::to_vec(&status) {
                Ok(bytes) => bytes,
                Err(error) => {
                    tracing::error!(error = %error, "failed to serialize HoneycombTripStatus");
                    return;
                }
            };
            let _ = tokio::time::timeout(
                OBSERVATION_CONTROL_WRITE_TIMEOUT,
                transport::write_frame(&mut stream, &response_bytes),
            )
            .await;
        }
        HiveObservationControlRequest::DispatchProjectAgentTask {
            project_id,
            task_id,
            role,
            topic,
        } => {
            let Some(path) = scoped_visual_project_path(ctx.journal.as_ref(), &project_id).await
            else {
                return;
            };
            let Some(status) = honeycomb.dispatch_scoped_delegation(
                &project_id,
                &path,
                &task_id,
                &role,
                &topic,
                unix_now_ms(),
            ) else {
                return;
            };
            let Ok(response_bytes) = serde_json::to_vec(&status) else {
                return;
            };
            let _ = tokio::time::timeout(
                OBSERVATION_CONTROL_WRITE_TIMEOUT,
                transport::write_frame(&mut stream, &response_bytes),
            )
            .await;
        }
        HiveObservationControlRequest::CompleteProjectAgentTask {
            project_id,
            task_id,
            role,
        } => {
            let Some(path) = scoped_visual_project_path(ctx.journal.as_ref(), &project_id).await
            else {
                return;
            };
            let Some(status) = honeycomb.complete_scoped_delegation(
                &project_id,
                &path,
                &task_id,
                &role,
                unix_now_ms(),
            ) else {
                return;
            };
            let Ok(response_bytes) = serde_json::to_vec(&status) else {
                return;
            };
            let _ = tokio::time::timeout(
                OBSERVATION_CONTROL_WRITE_TIMEOUT,
                transport::write_frame(&mut stream, &response_bytes),
            )
            .await;
        }
        HiveObservationControlRequest::ProjectAgentFileAccess {
            project_id,
            task_id,
            role,
            file_path,
            access_kind,
        } => {
            let Some(path) = scoped_visual_project_path(ctx.journal.as_ref(), &project_id).await
            else {
                return;
            };
            let Some(status) = honeycomb.dispatch_scoped_file_access(
                &project_id,
                &path,
                &task_id,
                &role,
                &file_path,
                &access_kind,
                unix_now_ms(),
            ) else {
                return;
            };
            let Ok(response_bytes) = serde_json::to_vec(&status) else {
                return;
            };
            let _ = tokio::time::timeout(
                OBSERVATION_CONTROL_WRITE_TIMEOUT,
                transport::write_frame(&mut stream, &response_bytes),
            )
            .await;
        }
        HiveObservationControlRequest::PollTripArrival { trip_id } => {
            let Some(status) = honeycomb.poll_trip_arrival(&trip_id, unix_now_ms()) else {
                return;
            };
            let response_bytes = match serde_json::to_vec(&status) {
                Ok(bytes) => bytes,
                Err(error) => {
                    tracing::error!(error = %error, "failed to serialize HoneycombTripStatus");
                    return;
                }
            };
            let _ = tokio::time::timeout(
                OBSERVATION_CONTROL_WRITE_TIMEOUT,
                transport::write_frame(&mut stream, &response_bytes),
            )
            .await;
        }
        HiveObservationControlRequest::CompleteAgentTask { role, topic } => {
            let Some(status) = honeycomb.complete_delegation(&role, &topic, unix_now_ms()) else {
                return;
            };
            let response_bytes = match serde_json::to_vec(&status) {
                Ok(bytes) => bytes,
                Err(error) => {
                    tracing::error!(error = %error, "failed to serialize HoneycombTripStatus");
                    return;
                }
            };
            let _ = tokio::time::timeout(
                OBSERVATION_CONTROL_WRITE_TIMEOUT,
                transport::write_frame(&mut stream, &response_bytes),
            )
            .await;
        }
        HiveObservationControlRequest::AgentFileAccess {
            role,
            topic,
            file_path,
            access_kind,
        } => {
            let Some(status) = honeycomb.dispatch_file_access(
                &role,
                &topic,
                &file_path,
                &access_kind,
                unix_now_ms(),
            ) else {
                return;
            };
            let response_bytes = match serde_json::to_vec(&status) {
                Ok(bytes) => bytes,
                Err(error) => {
                    tracing::error!(error = %error, "failed to serialize HoneycombTripStatus");
                    return;
                }
            };
            let _ = tokio::time::timeout(
                OBSERVATION_CONTROL_WRITE_TIMEOUT,
                transport::write_frame(&mut stream, &response_bytes),
            )
            .await;
        }
        HiveObservationControlRequest::NotifySettingsChanged => {
            let controller = HiveObservationController::new(daemon);
            controller.notify_settings_changed();
            // The shell changed settings: shorten the city-map wait instead of
            // waiting for the next scheduled maintenance pass.
            city_map.kick();
            let snapshot = controller.snapshot();
            let response_bytes = match serde_json::to_vec(&snapshot) {
                Ok(bytes) => bytes,
                Err(error) => {
                    tracing::error!(error = %error, "failed to serialize HiveObservationSnapshot");
                    return;
                }
            };
            if let Err(error) = tokio::time::timeout(
                OBSERVATION_CONTROL_WRITE_TIMEOUT,
                transport::write_frame(&mut stream, &response_bytes),
            )
            .await
            {
                let _ = error;
                tracing::debug!("observation control IPC write failed or timed out");
            }
        }
        HiveObservationControlRequest::GetObservationStatus => {
            let controller = HiveObservationController::new(daemon);
            let snapshot = controller.snapshot();
            let response_bytes = match serde_json::to_vec(&snapshot) {
                Ok(bytes) => bytes,
                Err(error) => {
                    tracing::error!(error = %error, "failed to serialize HiveObservationSnapshot");
                    return;
                }
            };
            if let Err(error) = tokio::time::timeout(
                OBSERVATION_CONTROL_WRITE_TIMEOUT,
                transport::write_frame(&mut stream, &response_bytes),
            )
            .await
            {
                let _ = error;
                tracing::debug!("observation control IPC write failed or timed out");
            }
        }
        HiveObservationControlRequest::GetHiveStateSnapshot => {
            let snapshot = match build_hive_state_snapshot_in_daemon(
                ctx.journal.as_ref(),
                ctx.gateway_config.as_ref(),
                &daemon,
            )
            .await
            {
                Ok(snapshot) => snapshot,
                Err(error) => {
                    tracing::warn!(%error, "Hive state unavailable");
                    return;
                }
            };
            let response_bytes = match serde_json::to_vec(&snapshot) {
                Ok(bytes) => bytes,
                Err(error) => {
                    tracing::error!(error = %error, "failed to serialize HiveStateSnapshot");
                    return;
                }
            };
            if let Err(error) = tokio::time::timeout(
                OBSERVATION_CONTROL_WRITE_TIMEOUT,
                transport::write_frame(&mut stream, &response_bytes),
            )
            .await
            {
                let _ = error;
                tracing::debug!("observation control IPC hive-state write failed or timed out");
            }
        }
    }
}

#[cfg(windows)]
async fn run_observation_control_server(
    ctx: ControlServerContext,
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    use tokio::net::windows::named_pipe::ServerOptions;

    let pipe_name = std::env::var(HIVE_OBSERVATION_CONTROL_PIPE_ENV)
        .ok()
        .filter(|value| !value.trim().is_empty())
        .unwrap_or_else(|| DEFAULT_HIVE_OBSERVATION_CONTROL_PIPE.to_owned());
    let sid = evohime_desktop_ipc::windows_security::current_user_sid()?;
    tracing::info!(pipe = %pipe_name, "observation control IPC server listening");

    loop {
        let mut security = evohime_desktop_ipc::windows_security::PipeSecurity::owner_only(&sid)?;
        let server = unsafe {
            ServerOptions::new().create_with_security_attributes_raw(&pipe_name, security.as_raw())
        }?;
        server.connect().await?;
        let conn_ctx = ctx.clone();
        tokio::spawn(async move {
            handle_observation_control_connection(server, conn_ctx).await;
        });
    }
}

#[cfg(unix)]
async fn run_observation_control_server(
    ctx: ControlServerContext,
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let socket_path = match std::env::var_os(HIVE_OBSERVATION_CONTROL_SOCKET_ENV) {
        Some(value) if !value.is_empty() => PathBuf::from(value),
        _ => {
            let paths = evohime_desktop_ipc::unix_runtime::UnixRuntimePaths::current()?;
            paths.directory.join("hive-observation.sock")
        }
    };
    if socket_path.exists() {
        let _ = std::fs::remove_file(&socket_path);
    }
    let listener = tokio::net::UnixListener::bind(&socket_path)?;
    tracing::info!(socket = %socket_path.display(), "observation control IPC server listening");

    loop {
        let (stream, _) = listener.accept().await?;
        let conn_ctx = ctx.clone();
        tokio::spawn(async move {
            handle_observation_control_connection(stream, conn_ctx).await;
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn runtime_loads_only_the_registered_projects_survey() {
        let dir = tempfile::tempdir().expect("tempdir");
        let db = evohime_hive::honeycomb_db::HiveDatabase::open(&dir.path().join("hive.db"))
            .expect("open db");
        let path = dir.path().to_string_lossy().into_owned();
        for (id, timestamp) in [("old", 1), ("current", 2)] {
            db.save_project_survey(&ProjectSurveyRecord {
                basis: None,
                project_id: id.into(),
                workspace_path: path.clone(),
                fingerprint: id.into(),
                summary: id.into(),
                updated_at_ms: timestamp,
                revision: 1,
                archived: false,
            })
            .expect("save survey");
        }
        let engine =
            evohime_hive::honeycomb_engine::HoneycombEngine::open(db, std::slice::from_ref(&path))
                .expect("open engine");
        let runtime = HoneycombRuntime {
            engine: Arc::new(std::sync::Mutex::new(engine)),
        };
        assert_eq!(
            runtime
                .load_by_project("current")
                .expect("read")
                .expect("current")
                .fingerprint,
            "current"
        );
        assert_eq!(
            runtime
                .load_by_project("old")
                .expect("read")
                .expect("old")
                .fingerprint,
            "old"
        );
        assert!(runtime.load_by_project("new").expect("read").is_none());
        assert_eq!(
            runtime
                .load(&path)
                .expect("read path")
                .expect("latest")
                .project_id,
            "current"
        );
    }

    #[test]
    fn scoped_visual_path_identity_requires_existing_directories_and_platform_case() {
        let root = tempfile::tempdir().expect("root");
        let upper = root.path().join("Repo");
        std::fs::create_dir(&upper).expect("upper");
        let lower = root.path().join("repo");
        #[cfg(not(windows))]
        {
            std::fs::create_dir(&lower).expect("lower");
            assert_ne!(
                scoped_visual_path_identity(upper.to_str().expect("utf8")),
                scoped_visual_path_identity(lower.to_str().expect("utf8"))
            );
        }
        #[cfg(windows)]
        {
            assert_eq!(
                scoped_visual_path_identity(upper.to_str().expect("utf8")),
                scoped_visual_path_identity(lower.to_str().expect("utf8"))
            );
        }
        assert!(scoped_visual_path_identity("relative-path").is_none());
        assert!(
            scoped_visual_path_identity(root.path().join("missing").to_str().expect("utf8"))
                .is_none()
        );
        let file = root.path().join("file");
        std::fs::write(&file, "fixture").expect("file");
        assert!(scoped_visual_path_identity(file.to_str().expect("utf8")).is_none());
    }

    #[test]
    fn scoped_visual_city_resolution_requires_unique_registered_path() {
        let a = tempfile::tempdir().expect("project a");
        let b = tempfile::tempdir().expect("project b");
        let a_path = a.path().to_string_lossy().into_owned();
        let b_path = b.path().to_string_lossy().into_owned();
        let runtime = HoneycombRuntime::in_memory(&[a_path.clone(), b_path.clone()]);
        let mut world = runtime.snapshot_world(false).expect("world");
        let a_city = HoneycombRuntime::scoped_city_id(&world, &a_path).expect("a");
        let b_city = HoneycombRuntime::scoped_city_id(&world, &b_path).expect("b");
        assert_ne!(a_city, b_city);
        assert!(HoneycombRuntime::scoped_city_id(&world, "").is_none());
        world
            .cities
            .iter_mut()
            .find(|city| city.id == b_city)
            .expect("b")
            .project_path = a_path.clone();
        assert!(HoneycombRuntime::scoped_city_id(&world, &a_path).is_none());
        assert!(HoneycombRuntime::scoped_city_id(&world, &b_path).is_none());
    }

    #[test]
    fn survey_city_gate_requires_the_approved_modules_to_be_present() {
        let blueprint = parse_hive_city_blueprint(
            r#"<hive_city_blueprint>{"schema_version":2,"modules":[{"path":".","name":"App","kind":"service","sector_id":"app","language":"rust"},{"path":"Assets","name":"Resources","kind":"assets","sector_id":"app","language":"assets"}],"sectors":[{"id":"app","label":"App","accent_hue":210}],"worker_groups":[{"role_id":"app_builder","label":"App Builder","objective":"Build the app","module_paths":[".","Assets"],"capacity":1}],"edges":[{"from":".","to":"Assets","kind":"uses"}]}</hive_city_blueprint>"#,
        )
        .expect("valid blueprint");
        let mut city = evohime_hive_contract::honeycomb::HoneycombCity {
            id: "city-repo-0".to_owned(),
            project_path: "D:\\projects\\demo".to_owned(),
            project_name: "demo".to_owned(),
            is_primary: true,
            has_queen_citadel: true,
            queen_working: false,
            citadel_exits_count: 1,
            world_center_x: 0.0,
            world_center_y: 0.0,
            max_ring: 2,
            sectors: vec![evohime_hive_contract::honeycomb::HoneycombSector {
                id: "city-repo-0:sector:app_builder".to_owned(),
                city_id: "city-repo-0".to_owned(),
                coord: evohime_hive_contract::honeycomb::HoneycombHexCoord { q: 0, r: 1 },
                ring: 1,
                label: "App Builder".to_owned(),
                role: "app_builder".to_owned(),
                capacity: 1,
                agents: Vec::new(),
            }],
            modules: vec![
                evohime_hive_contract::honeycomb::HoneycombModuleNode {
                    id: "city-repo-0:mod:.".to_owned(),
                    city_id: "city-repo-0".to_owned(),
                    coord: evohime_hive_contract::honeycomb::HoneycombHexCoord { q: 0, r: 2 },
                    ring: 2,
                    name: "App".to_owned(),
                    kind: "service".to_owned(),
                    sector_id: "app".to_owned(),
                    sector_label: "App".to_owned(),
                    sector_hue: 210,
                    relative_path: ".".to_owned(),
                    file_count: 1,
                    line_count: 1,
                    language: "rust".to_owned(),
                    file_houses: Vec::new(),
                },
                evohime_hive_contract::honeycomb::HoneycombModuleNode {
                    id: "city-repo-0:mod:Assets".to_owned(),
                    city_id: "city-repo-0".to_owned(),
                    coord: evohime_hive_contract::honeycomb::HoneycombHexCoord { q: 1, r: 2 },
                    ring: 2,
                    name: "Resources".to_owned(),
                    kind: "assets".to_owned(),
                    sector_id: "app".to_owned(),
                    sector_label: "App".to_owned(),
                    sector_hue: 210,
                    relative_path: "Assets".to_owned(),
                    file_count: 2,
                    line_count: 0,
                    language: "assets".to_owned(),
                    file_houses: Vec::new(),
                },
            ],
            edges: vec![evohime_hive_contract::honeycomb::HoneycombEdge {
                id: "city-repo-0:edge:0".to_owned(),
                city_id: "city-repo-0".to_owned(),
                from_id: "city-repo-0:mod:.".to_owned(),
                to_id: "city-repo-0:mod:Assets".to_owned(),
                kind: "uses".to_owned(),
                active: true,
            }],
        };

        assert!(city_matches_survey_blueprint(&city, &blueprint, 1));
        city.edges[0].to_id.make_ascii_lowercase();
        assert!(!city_matches_survey_blueprint(&city, &blueprint, 1));
        city.edges[0].to_id = city.modules[1].id.clone();
        city.modules.clear();
        assert!(!city_matches_survey_blueprint(&city, &blueprint, 1));
    }

    #[test]
    fn sync_rate_limits_from_payload_records_and_clears() {
        let now_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX))
            .unwrap_or_default();
        let future_ms = now_ms + 60_000;
        let model = "test-ipc-rate-limit-sync-model";

        evohime_model_gateway::clear_rate_limit(model);
        sync_rate_limits_from_payload(&serde_json::json!({
            "rate_limits": {
                "test-ipc-rate-limit-sync-model": future_ms
            }
        }));
        assert_eq!(
            evohime_model_gateway::rate_limited_until(model),
            Some(future_ms)
        );

        use evohime_model_gateway::rate_limit_signal::{
            rate_limit_hint, RateLimitHint, RateLimitHintKind,
        };
        assert_eq!(
            rate_limit_hint(model).map(|h| h.kind),
            Some(RateLimitHintKind::Unclassified)
        );
        sync_rate_limits_from_payload(&serde_json::json!({
            "rate_limits": {"test-ipc-rate-limit-sync-model":future_ms},
            "rate_limit_details":{"test-ipc-rate-limit-sync-model":{"until_ms":future_ms,"kind":"unknown_quota"}}
        }));
        assert_eq!(
            rate_limit_hint(model),
            Some(RateLimitHint {
                until_ms: future_ms,
                kind: RateLimitHintKind::UnknownQuota
            })
        );
        // A stale or inconsistent classification must not replace the deadline.
        sync_rate_limits_from_payload(&serde_json::json!({
            "rate_limits": {"test-ipc-rate-limit-sync-model":future_ms},
            "rate_limit_details":{"test-ipc-rate-limit-sync-model":{"until_ms":future_ms-1,"kind":"known_quota"}}
        }));
        assert_eq!(
            rate_limit_hint(model).map(|h| h.kind),
            Some(RateLimitHintKind::Unclassified)
        );
        sync_rate_limits_from_payload(&serde_json::json!({
            "rate_limits": {}
        }));
        assert_eq!(evohime_model_gateway::rate_limited_until(model), None);
    }

    #[test]
    fn build_start_task_sets_client_message_id_for_hive_conversation() {
        let start = build_start_task(HiveTaskDispatchRequest {
            task_id: "eva-pulse-12345678-1234-1234-1234-1234567890ab".into(),
            prompt: "Run proactive evolution".into(),
            workspace_root: Some("D:\\github\\EvoHime".into()),
            project_root: Some("D:\\github\\EvoHime".into()),
            project_id: None,
            preferred_route_hint: Some("hive_fallback".into()),
        });
        assert_eq!(start.conversation_id, "hive-system-chat");
        assert_eq!(
            start.client_message_id,
            "eva-pulse-12345678-1234-1234-1234-1234567890ab"
        );
        assert_eq!(start.preferred_route_hint, "hive_fallback");
    }

    #[test]
    fn snapshot_to_settings_preserves_agent_limits() {
        let directory = tempfile::tempdir().unwrap();
        let mut settings = HiveSettings {
            max_parallel_subagents: 7,
            max_subagents_per_worker: 3,
            ..HiveSettings::default()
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
        settings
            .set_project_max_parallel_subagents(&id, Some(0))
            .unwrap();
        let restored = snapshot_to_settings(&HiveStateSnapshot::empty(&settings));
        assert_eq!(
            restored.project_by_id(&id).unwrap().max_parallel_subagents,
            Some(0)
        );
        assert_eq!(restored.max_parallel_subagents, 7);
        assert_eq!(restored.max_subagents_per_worker, 3);
    }

    #[test]
    fn snapshot_to_settings_preserves_observation_intervals() {
        let settings = HiveSettings {
            local_observation_interval_secs: 15,
            llm_dispatch_interval_secs: 600,
            ..HiveSettings::default()
        };
        let snapshot = HiveStateSnapshot::empty(&settings);
        let restored = snapshot_to_settings(&snapshot);
        assert_eq!(restored.local_observation_interval_secs, 15);
        assert_eq!(restored.llm_dispatch_interval_secs, 600);
    }

    #[test]
    fn snapshot_to_settings_preserves_reasoning_effort_and_context_tokens() {
        let snapshot = HiveStateSnapshot {
            hive_reasoning_effort: Some("high".to_owned()),
            hive_max_context_tokens: Some(256_000),
            hive_context_compression_tokens: Some(240_000),
            ..HiveStateSnapshot::empty(&HiveSettings::default())
        };
        let restored = snapshot_to_settings(&snapshot);
        assert_eq!(restored.hive_reasoning_effort.as_deref(), Some("high"));
        assert_eq!(restored.hive_max_context_tokens, Some(256_000));
        assert_eq!(restored.hive_context_compression_tokens, Some(240_000));
    }

    #[test]
    fn snapshot_to_settings_preserves_project_permissions() {
        let path = "D:\\projects\\demo".to_owned();
        let permissions = evohime_hive_contract::HiveProjectPermissions {
            read: true,
            edit: true,
            run_commands: false,
            commit: true,
            push: false,
            ..Default::default()
        };
        let mut project_permissions = std::collections::BTreeMap::new();
        project_permissions.insert(path.clone(), permissions);
        let snapshot = HiveStateSnapshot {
            project_permissions,
            ..HiveStateSnapshot::empty(&HiveSettings::default())
        };
        assert_eq!(
            snapshot_to_settings(&snapshot).project_permissions[&path],
            permissions
        );
    }

    // -------------------------------------------------------------------
    // City archipelago map (plan 199.2)
    // -------------------------------------------------------------------

    use evohime_hive::pulse::{
        FailedWorkerContext, HiveObservationOptions, ObservationCycleReport, ObservationFuture,
        ObservationProbe, ObservationTaskSink, RoadmapItem,
    };

    /// Probe seam that never observes successfully.
    struct NoopProbe;

    impl ObservationProbe for NoopProbe {
        fn observe(&self) -> ObservationFuture<'_, Result<ObservationCycleReport, String>> {
            Box::pin(async { Err("noop".to_owned()) })
        }
    }

    /// Sink seam that never dispatches tasks.
    struct NoopSink;

    impl ObservationTaskSink for NoopSink {
        fn dispatch_recovery(
            &self,
            _failed_workers: &[FailedWorkerContext],
            _project_root: Option<&str>,
        ) -> ObservationFuture<'_, Result<String, String>> {
            Box::pin(async { Err("noop".to_owned()) })
        }

        fn dispatch_evolution(
            &self,
            _items: &[RoadmapItem],
            _project_root: Option<&str>,
            _survey_summary: Option<&str>,
        ) -> ObservationFuture<'_, Result<String, String>> {
            Box::pin(async { Err("noop".to_owned()) })
        }
    }

    /// Spawns an observation daemon with inert seams for control-connection tests.
    fn noop_daemon() -> HiveObservationDaemon {
        HiveObservationDaemon::spawn(
            Arc::new(NoopProbe),
            Arc::new(NoopSink),
            HiveObservationOptions::default(),
            None,
        )
    }

    struct NoopJournal;

    impl HiveJournalProvider for NoopJournal {
        fn latest_sequence(&self) -> evohime_hive_contract::BoxFuture<'_, i64> {
            Box::pin(async { 0 })
        }
        fn replay_events(
            &self,
            _after_sequence: i64,
            _limit: usize,
        ) -> evohime_hive_contract::BoxFuture<
            '_,
            Result<
                Vec<evohime_hive_contract::HiveEventRecord>,
                evohime_hive_contract::HiveContractError,
            >,
        > {
            Box::pin(async { Ok(Vec::new()) })
        }
        fn record_audit<'a>(
            &'a self,
            _task_id: &'a str,
            _event_type: &'a str,
            _payload: &'a [u8],
        ) -> evohime_hive_contract::BoxFuture<
            'a,
            Result<(), evohime_hive_contract::HiveContractError>,
        > {
            Box::pin(async { Ok(()) })
        }
        fn prune_signal_records<'a>(
            &'a self,
            _event_types: &'a [&'a str],
            _keep_limit: usize,
        ) -> evohime_hive_contract::BoxFuture<'a, ()> {
            Box::pin(async {})
        }
        fn load_hive_settings_json(
            &self,
        ) -> evohime_hive_contract::BoxFuture<
            '_,
            Result<Option<serde_json::Value>, evohime_hive_contract::HiveContractError>,
        > {
            Box::pin(async { Ok(None) })
        }
        fn save_hive_settings_json<'a>(
            &'a self,
            _settings: &'a serde_json::Value,
        ) -> evohime_hive_contract::BoxFuture<
            'a,
            Result<(), evohime_hive_contract::HiveContractError>,
        > {
            Box::pin(async { Ok(()) })
        }
        fn persistent_agent_roles(&self) -> evohime_hive_contract::BoxFuture<'_, Vec<String>> {
            Box::pin(async { Vec::new() })
        }
        fn task_metrics(&self, _now_ms: i64) -> evohime_hive_contract::BoxFuture<'_, (u32, u64)> {
            Box::pin(async { (0, 0) })
        }
        fn filter_hive_root_tasks(
            &self,
            _roots: Vec<String>,
        ) -> evohime_hive_contract::BoxFuture<'_, Vec<String>> {
            Box::pin(async { Vec::new() })
        }
        fn model_dispatch_windows<'a>(
            &'a self,
            _provider: &'a str,
            _model: &'a str,
            _now_ms: i64,
            _minute_window_ms: i64,
            _hour_window_ms: i64,
            _day_window_ms: i64,
        ) -> evohime_hive_contract::BoxFuture<
            'a,
            Result<
                evohime_hive_contract::HiveDispatchWindows,
                evohime_hive_contract::HiveContractError,
            >,
        > {
            Box::pin(async { Ok(evohime_hive_contract::HiveDispatchWindows::default()) })
        }
        fn model_usage_since<'a>(
            &'a self,
            _start_ms: i64,
            _provider: &'a str,
            _model: &'a str,
        ) -> evohime_hive_contract::BoxFuture<
            'a,
            Result<
                Vec<evohime_hive_contract::HiveModelUsage>,
                evohime_hive_contract::HiveContractError,
            >,
        > {
            Box::pin(async { Ok(Vec::new()) })
        }
        fn route_tokens_since<'a>(
            &'a self,
            _start_ms: i64,
            _route_scope: &'a str,
        ) -> evohime_hive_contract::BoxFuture<
            'a,
            Result<u64, evohime_hive_contract::HiveContractError>,
        > {
            Box::pin(async { Ok(0) })
        }
        fn register_worktree_lease(
            &self,
            _request: evohime_hive_contract::HiveWorktreeLeaseRequest,
        ) -> evohime_hive_contract::BoxFuture<'_, ()> {
            Box::pin(async {})
        }
        fn has_active_workflow_run<'a>(
            &'a self,
            _task_id: &'a str,
        ) -> evohime_hive_contract::BoxFuture<'a, bool> {
            Box::pin(async { false })
        }
        fn mark_worktree_cleanup_pending<'a>(
            &'a self,
            _worktree_id: &'a str,
        ) -> evohime_hive_contract::BoxFuture<'a, ()> {
            Box::pin(async {})
        }
    }

    /// Sends one framed control request against an in-memory stream and returns
    /// the framed response; the connection task is joined to surface panics.
    async fn exchange_control_frame(request: &[u8]) -> Result<Vec<u8>, Box<dyn std::error::Error>> {
        let (mut client, server) = tokio::io::duplex(256 * 1024);
        let connection = tokio::spawn(handle_observation_control_connection(
            server,
            ControlServerContext {
                daemon: noop_daemon(),
                city_map: CityMapRuntime::default(),
                honeycomb: HoneycombRuntime::default(),
                journal: Arc::new(NoopJournal),
                gateway_config: None,
            },
        ));
        transport::write_frame(&mut client, request).await?;
        let response =
            tokio::time::timeout(Duration::from_secs(5), transport::read_frame(&mut client))
                .await??;
        connection.await.expect("connection task");
        Ok(response)
    }

    #[test]
    fn city_map_cache_hit_keeps_snapshot_instance() {
        let runtime = CityMapRuntime::default();
        let job = CityMapJob {
            watched_repositories: Vec::new(),
            now_ms: unix_now_ms(),
        };
        run_city_map_job(&runtime, &job).expect("first city map pass");
        let first = runtime.current(unix_now_ms());
        run_city_map_job(&runtime, &job).expect("second city map pass");
        let second = runtime.current(unix_now_ms());
        assert!(
            Arc::ptr_eq(&first, &second),
            "unchanged pass must republish the same snapshot instance"
        );
        assert_eq!(first.revision_hash, second.revision_hash);
        assert_eq!(first.generated_at_ms, second.generated_at_ms);
        assert_eq!(first.capital.id, CAPITAL_ISLAND_ID);
        assert!(first.satellites.is_empty());
    }

    #[test]
    fn city_map_new_satellite_changes_revision() {
        let runtime = CityMapRuntime::default();
        let empty_job = CityMapJob {
            watched_repositories: Vec::new(),
            now_ms: unix_now_ms(),
        };
        run_city_map_job(&runtime, &empty_job).expect("empty city map pass");
        let baseline = runtime.current(unix_now_ms());
        assert!(baseline.satellites.is_empty());

        let capital_temp = tempfile::tempdir().expect("capital tempdir");
        let capital_src = capital_temp.path().join("src");
        std::fs::create_dir_all(&capital_src).expect("capital src dir");
        std::fs::write(capital_src.join("lib.rs"), "pub fn capital() {}\n").expect("capital file");

        let temp = tempfile::tempdir().expect("tempdir");
        let src = temp.path().join("src");
        std::fs::create_dir_all(&src).expect("src dir");
        std::fs::write(src.join("main.rs"), "fn main() {}\n").expect("source file");

        let job = CityMapJob {
            watched_repositories: vec![
                capital_temp.path().to_string_lossy().into_owned(),
                temp.path().to_string_lossy().into_owned(),
            ],
            now_ms: unix_now_ms(),
        };
        run_city_map_job(&runtime, &job).expect("satellite city map pass");
        let updated = runtime.current(unix_now_ms());
        assert_eq!(updated.satellites.len(), 1);
        let satellite = &updated.satellites[0];
        assert_eq!(satellite.role, CityIslandRole::Satellite);
        assert_eq!(satellite.source, CityIslandSource::LiveWorkspace);
        assert_eq!(satellite.status, city_map_status_ready());
        assert_ne!(updated.revision_hash, baseline.revision_hash);
    }

    fn city_map_status_ready() -> evohime_hive::city_map::CityIslandStatus {
        evohime_hive::city_map::CityIslandStatus::Ready
    }

    #[test]
    fn capital_scan_timeout_keeps_last_ready_island() {
        let temp = tempfile::tempdir().expect("tempdir");
        let src = temp.path().join("src");
        std::fs::create_dir_all(&src).expect("src dir");
        std::fs::write(src.join("lib.rs"), "pub fn ready() {}\n").expect("source file");
        let ready = scan_island(
            temp.path(),
            CAPITAL_ISLAND_ID.to_owned(),
            "capital",
            CityIslandRole::Capital,
            None,
        )
        .expect("ready scan");
        assert_eq!(ready.status, CityIslandStatus::Ready);

        let timed_out = unavailable_island(
            CAPITAL_ISLAND_ID.to_owned(),
            "capital".to_owned(),
            CityIslandRole::Capital,
            CityIslandUnavailableReason::ScanTimeout,
        );
        let kept = capital_after_failed_scan(timed_out, Some(&ready));
        assert_eq!(kept.status, CityIslandStatus::Stale);
        assert_eq!(kept.buildings, ready.buildings);
        assert_ne!(kept.revision_hash, ready.revision_hash);

        let mut partial = ready.clone();
        partial.status = CityIslandStatus::Partial;
        partial.reason = Some(CityIslandUnavailableReason::ScanTimeout);
        let partial = prepare_island(partial);
        let timeout = unavailable_island(
            CAPITAL_ISLAND_ID.to_owned(),
            "capital".to_owned(),
            CityIslandRole::Capital,
            CityIslandUnavailableReason::ScanTimeout,
        );
        let retained_partial = capital_after_failed_scan(timeout, Some(&partial));
        assert_eq!(retained_partial.status, CityIslandStatus::Stale);
        assert_eq!(retained_partial.buildings, partial.buildings);

        let missing = unavailable_island(
            CAPITAL_ISLAND_ID.to_owned(),
            "capital".to_owned(),
            CityIslandRole::Capital,
            CityIslandUnavailableReason::RepoNotFound,
        );
        let surfaced = capital_after_failed_scan(missing, Some(&ready));
        assert_eq!(surfaced.status, CityIslandStatus::Unavailable);
        assert_eq!(
            surfaced.reason,
            Some(CityIslandUnavailableReason::RepoNotFound)
        );
    }

    #[test]
    fn city_map_rescans_capital_cached_as_unavailable() {
        let runtime = CityMapRuntime::default();
        let capital_temp = tempfile::tempdir().expect("capital tempdir");
        let src = capital_temp.path().join("src");
        std::fs::create_dir_all(&src).expect("capital src dir");
        std::fs::write(src.join("lib.rs"), "pub fn capital() {}\n").expect("capital file");
        let capital_path = capital_temp.path().to_string_lossy().into_owned();
        let key = canonical_path_string(&capital_path);
        let fingerprint = repository_fingerprint_with_deadline(Path::new(&capital_path), None)
            .expect("fingerprint");
        {
            let mut shared = runtime.shared.lock().expect("city map lock");
            shared.capital_island = Some(unavailable_island(
                CAPITAL_ISLAND_ID.to_owned(),
                "capital".to_owned(),
                CityIslandRole::Capital,
                CityIslandUnavailableReason::ScanTimeout,
            ));
            shared.capital_fingerprint = Some((key, fingerprint));
        }
        let job = CityMapJob {
            watched_repositories: vec![capital_path],
            now_ms: unix_now_ms(),
        };
        run_city_map_job(&runtime, &job).expect("capital rescan pass");
        let snapshot = runtime.current(unix_now_ms());
        assert_eq!(snapshot.capital.status, CityIslandStatus::Ready);
        assert_eq!(snapshot.capital.source, CityIslandSource::LiveWorkspace);
        assert!(!snapshot.capital.buildings.is_empty());
    }

    #[tokio::test]
    async fn control_connection_get_city_map_returns_snapshot_frame() {
        let request = serde_json::json!({ "command": "get_city_map" }).to_string();
        let response = exchange_control_frame(request.as_bytes())
            .await
            .expect("city map exchange");
        let value: serde_json::Value = serde_json::from_slice(&response).expect("city map JSON");
        assert!(value.get("error").is_none(), "get_city_map must not error");
        let snapshot: HiveCityMapSnapshot = serde_json::from_value(value).expect("typed snapshot");
        assert_eq!(
            snapshot.capital.id, CAPITAL_ISLAND_ID,
            "cold start publishes the embedded capital"
        );
        assert!(snapshot.satellites.is_empty());
        assert!(!snapshot.revision_hash.is_empty());
    }

    #[tokio::test]
    async fn control_connection_get_observation_status_keeps_contract() {
        let request = serde_json::json!({ "command": "get_observation_status" }).to_string();
        let response = exchange_control_frame(request.as_bytes())
            .await
            .expect("status exchange");
        let value: serde_json::Value = serde_json::from_slice(&response).expect("status JSON");
        for key in [
            "schema_version",
            "owner",
            "status",
            "enabled",
            "next_wake_at_ms",
        ] {
            assert!(value.get(key).is_some(), "missing `{key}` in {value}");
        }
        assert_eq!(value["status"], "observing");
        assert_eq!(value["enabled"], true);
    }

    #[tokio::test]
    async fn control_connection_unknown_command_answers_invalid_request() {
        let request = serde_json::json!({ "command": "definitely_unknown" }).to_string();
        let response = exchange_control_frame(request.as_bytes())
            .await
            .expect("unknown command exchange");
        let value: serde_json::Value = serde_json::from_slice(&response).expect("error JSON");
        let error = value
            .get("error")
            .and_then(serde_json::Value::as_str)
            .expect("error string");
        assert!(
            error.starts_with("invalid_request:"),
            "unexpected error payload: {error}"
        );
    }

    #[test]
    fn honeycomb_stays_paused_without_vehicles_when_autonomy_is_disabled_and_idle() {
        let settings = HiveSettings::default();
        let mut state = HiveStateSnapshot::empty(&settings);
        state.observation_status =
            evohime_hive::state::HIVE_OBSERVATION_WAITING_FOR_TASKS.to_string();
        state.proactive_evolution_enabled = false;

        let dir = tempfile::tempdir().expect("tempdir");
        let db = evohime_hive::honeycomb_db::HiveDatabase::open(&dir.path().join("hive.db"))
            .expect("open db");
        let engine = evohime_hive::honeycomb_engine::HoneycombEngine::open(
            db,
            &["C:/Projects/EvoHime".to_string()],
        )
        .expect("open engine");
        let runtime = HoneycombRuntime {
            engine: Arc::new(std::sync::Mutex::new(engine)),
        };

        runtime.sync_maintenance(&state, &settings, 1_000);
        let world = runtime.snapshot_world(false).expect("world");
        assert!(world.paused);
        assert!(!world.queen_working);
        assert!(world.active_dispatches.is_empty());
        assert!(world.cities[0].sectors.is_empty());
    }

    #[test]
    fn maintenance_never_synthesizes_modern_worker_trips_from_active_snapshot() {
        let a = tempfile::tempdir().expect("project a");
        let b = tempfile::tempdir().expect("project b");
        let mut settings = HiveSettings::default();
        let a_id = settings
            .register_project(
                a.path().to_str().expect("path"),
                Some("A"),
                Default::default(),
            )
            .expect("a")
            .project_id
            .clone();
        let b_project = settings
            .register_project(
                b.path().to_str().expect("path"),
                Some("B"),
                Default::default(),
            )
            .expect("b");
        let b_id = b_project.project_id.clone();
        let b_path = b_project.path.clone();
        let runtime = HoneycombRuntime::in_memory(&settings.watched_repositories);
        let mut state = HiveStateSnapshot::empty(&settings);
        state.proactive_evolution_enabled = true;
        state.observation_status =
            evohime_hive::state::HIVE_OBSERVATION_WAITING_FOR_TASKS.to_string();
        state.queen.status = evohime_hive::state::HIVE_QUEEN_ACTIVE.to_string();
        let task = "parent:role-researcher-77777777-7777-4777-8777-777777777777";
        for (id, project_id) in [
            (task, Some(b_id.clone())),
            ("parent:role-researcher-invalid", Some(a_id)),
            ("parent:role-researcher-88888888-8888-4888-8888-888888888888", None),
            ("abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789abcd", None),
        ] {
            state.active_agents.push(evohime_hive::state::HiveActiveAgent {
                id: id.into(),
                display_name: Some("Same topic".into()),
                role: "researcher".into(),
                current_action: "reading".into(),
                depth: 1,
                spawned_subagents: 0,
                ceiling: 4,
                session: None,
                project_id,
            });
        }
        // Snapshot arrives before the real scoped visual event.
        runtime.sync_maintenance(&state, &settings, 1_000);
        let world = runtime.snapshot_world(false).expect("snapshot");
        assert!(world.active_dispatches.is_empty());
        assert!(world
            .cities
            .iter()
            .all(|city| city.sectors.iter().all(|sector| sector.agents.is_empty())));
        let actual = runtime
            .dispatch_scoped_delegation(&b_id, &b_path, task, "researcher", "Same topic", 1_001)
            .expect("actual scoped dispatch");
        assert_eq!(actual.agent_id, task);
        runtime.sync_maintenance(&state, &settings, 1_002);
        let world = runtime.snapshot_world(false).expect("snapshot");
        let city_id = HoneycombRuntime::scoped_city_id(&world, &b_path).expect("b city");
        let nodes: Vec<_> = world
            .cities
            .iter()
            .flat_map(|city| {
                city.sectors.iter().flat_map(move |sector| {
                    sector.agents.iter().map(move |agent| (&city.id, &agent.id))
                })
            })
            .collect();
        assert_eq!(nodes, vec![(&city_id, &actual.agent_id)]);
        assert_eq!(world.active_dispatches.len(), 1);
        assert_eq!(world.active_dispatches[0].city_id, city_id);
        assert_eq!(world.active_dispatches[0].agent_id, task);
    }

    #[test]
    fn honeycomb_parks_vehicles_when_manual_task_finishes_with_autonomy_disabled() {
        let settings = HiveSettings::default();
        let mut state = HiveStateSnapshot::empty(&settings);
        state.observation_status =
            evohime_hive::state::HIVE_OBSERVATION_WAITING_FOR_TASKS.to_string();
        state.proactive_evolution_enabled = false;
        state.queen.status = evohime_hive::state::HIVE_QUEEN_ACTIVE.to_string();
        state
            .active_agents
            .push(evohime_hive::state::HiveActiveAgent {
                id: "agent-1".to_string(),
                display_name: Some("Исполнитель #1".to_string()),
                role: "executor".to_string(),
                current_action: "проверка кода".to_string(),
                depth: 1,
                spawned_subagents: 0,
                ceiling: 4,
                session: None,
                project_id: None,
            });

        let dir = tempfile::tempdir().expect("tempdir");
        let db = evohime_hive::honeycomb_db::HiveDatabase::open(&dir.path().join("hive.db"))
            .expect("open db");
        let engine = evohime_hive::honeycomb_engine::HoneycombEngine::open(
            db,
            &["C:/Projects/EvoHime".to_string()],
        )
        .expect("open engine");
        let runtime = HoneycombRuntime {
            engine: Arc::new(std::sync::Mutex::new(engine)),
        };

        runtime.sync_maintenance(&state, &settings, 2_000);
        let disabled_world = runtime.snapshot_world(false).expect("disabled world");
        assert!(disabled_world.paused);
        assert!(!disabled_world.queen_working);
        assert!(disabled_world.active_dispatches.is_empty());

        state.proactive_evolution_enabled = true;
        runtime.sync_maintenance(&state, &settings, 3_000);
        let active_world = runtime.snapshot_world(false).expect("active world");
        assert!(!active_world.paused);
        assert!(active_world.queen_working);
        assert_eq!(active_world.active_dispatches.len(), 1);

        state.proactive_evolution_enabled = false;
        runtime.sync_maintenance(&state, &settings, 4_000);
        let idle_world = runtime.snapshot_world(false).expect("idle world");
        assert!(idle_world.paused);
        assert!(!idle_world.queen_working);
        assert!(idle_world.active_dispatches.is_empty());
    }

    #[test]
    fn honeycomb_retires_avatars_of_finished_agents() {
        let settings = HiveSettings::default();
        let mut state = HiveStateSnapshot::empty(&settings);
        state.observation_status =
            evohime_hive::state::HIVE_OBSERVATION_WAITING_FOR_TASKS.to_string();
        state.proactive_evolution_enabled = true;
        state.queen.status = evohime_hive::state::HIVE_QUEEN_ACTIVE.to_string();
        state
            .active_agents
            .push(evohime_hive::state::HiveActiveAgent {
                id: "agent-1".to_string(),
                display_name: Some("Исполнитель #1".to_string()),
                role: "executor".to_string(),
                current_action: "проверка кода".to_string(),
                depth: 1,
                spawned_subagents: 0,
                ceiling: 4,
                session: None,
                project_id: None,
            });

        let dir = tempfile::tempdir().expect("tempdir");
        let db = evohime_hive::honeycomb_db::HiveDatabase::open(&dir.path().join("hive.db"))
            .expect("open db");
        let engine = evohime_hive::honeycomb_engine::HoneycombEngine::open(
            db,
            &["C:/Projects/EvoHime".to_string()],
        )
        .expect("open engine");
        let runtime = HoneycombRuntime {
            engine: Arc::new(std::sync::Mutex::new(engine)),
        };

        // Активный агент получает аватар на сцене с человекочитаемым именем.
        runtime.sync_maintenance(&state, &settings, 1_000);
        let active_world = runtime.snapshot_world(false).expect("active world");
        let active_names: Vec<String> = active_world
            .cities
            .iter()
            .flat_map(|city| city.sectors.iter())
            .flat_map(|sector| sector.agents.iter())
            .map(|agent| agent.name.clone())
            .collect();
        assert_eq!(active_names, vec!["Исполнитель #1".to_string()]);

        // Сразу после завершения задачи (после прибытия машины) агент остаётся
        // на сцене для переиспользования в спокойном состоянии, не удаляется.
        state.active_agents.clear();
        runtime.sync_maintenance(&state, &settings, 20_000);
        let retained_world = runtime.snapshot_world(false).expect("retained world");
        let retained_agents: Vec<_> = retained_world
            .cities
            .iter()
            .flat_map(|city| city.sectors.iter())
            .flat_map(|sector| sector.agents.iter())
            .collect();
        assert_eq!(retained_agents.len(), 1);
        assert!(!retained_agents[0].busy);

        // После истечения TTL простоя устаревший агент удаляется вместе с
        // опустевшим сектором.
        runtime.sync_maintenance(
            &state,
            &settings,
            1_000 + evohime_hive::honeycomb_engine::AGENT_IDLE_RETIRE_TTL_MS,
        );
        let idle_world = runtime.snapshot_world(false).expect("idle world");
        assert!(idle_world
            .cities
            .iter()
            .all(|city| city.sectors.iter().all(|sector| sector.agents.is_empty())));
        assert!(idle_world.active_dispatches.is_empty());
    }

    #[test]
    fn snapshot_to_settings_round_trips_watched_repositories() {
        let settings = HiveSettings {
            watched_repositories: vec![r"C:\Projects\MyRepo".to_string()],
            ..Default::default()
        };
        let snapshot = HiveStateSnapshot::empty(&settings);
        assert_eq!(snapshot.watched_repositories.len(), 1);

        let restored = snapshot_to_settings(&snapshot);
        assert_eq!(
            restored.watched_repositories,
            vec![r"C:\Projects\MyRepo".to_string()]
        );
    }

    #[test]
    fn snapshot_to_settings_round_trips_projects() {
        let dir = std::env::temp_dir();
        let path = dir.to_string_lossy().into_owned();
        let mut settings = HiveSettings::default();
        let perms = evohime_hive_contract::HiveProjectPermissions {
            read: true,
            allow_self_tools: true,
            allow_autonomous_pulse: true,
            ..Default::default()
        };
        settings
            .register_project(&path, Some("TempProject"), perms)
            .expect("register temp project");
        let snapshot = HiveStateSnapshot::empty(&settings);
        assert_eq!(snapshot.projects.len(), 1);

        let restored = snapshot_to_settings(&snapshot);
        assert_eq!(restored.projects.len(), 1);
        assert_eq!(
            restored.projects[0].project_id,
            settings.projects[0].project_id
        );
        assert_eq!(restored.projects[0].name, "TempProject");
        assert!(restored.projects[0].permissions.allow_autonomous_pulse);
        assert_eq!(restored.watched_repositories.len(), 1);
    }
}
