use evohime_cli::Command;
use evohime_cli::ExitCode;

use crate::endpoint::connect;
use crate::windows_controls;
use crate::windows_output;
use crate::windows_run::run_task;
use crate::windows_watch::{approval_mode, watch_events};

pub async fn run(command: Command) -> ExitCode {
    // The local bridge must never fall back to another transport or begin a
    // model/provider setup. Its established session handshake is time-bounded.
    let bridge = command.is_local_bridge();
    let connected = if bridge {
        match tokio::time::timeout(std::time::Duration::from_secs(10), connect(0)).await {
            Ok(result) => result,
            Err(_) => Err("local_bridge_unavailable".to_owned()),
        }
    } else {
        connect(0).await
    };
    let mut client = match connected {
        Ok(client) => client,
        Err(error) => {
            if bridge {
                eprintln!("local_bridge_unavailable");
            } else {
                eprintln!("{error}");
            }
            return ExitCode::CoreUnavailable;
        }
    };
    match command {
        Command::BridgeRequest => match read_bridge_stdin(64) {
            Ok(key) => bridge_result(client.local_bridge_request(&key).await),
            Err(()) => ExitCode::InvalidInvocation,
        },
        Command::BridgeStatus {
            connection_id,
            project_id,
        } => match read_bridge_stdin(1024) {
            Ok(key) => {
                let result = client
                    .local_bridge_status_for_project(&connection_id, &key, project_id.as_deref())
                    .await;
                key.into_bytes().fill(0);
                bridge_result(result)
            }
            Err(()) => ExitCode::InvalidInvocation,
        },
        Command::BridgeInventory { connection_id } => match read_bridge_stdin(1024) {
            Ok(key) => {
                let result = client.local_bridge_inventory(&connection_id, &key).await;
                key.into_bytes().fill(0);
                bridge_result(result)
            }
            Err(()) => ExitCode::InvalidInvocation,
        },
        Command::BridgeSubmitProposal {
            connection_id,
            proposal_id,
            project_id,
        } => match read_bridge_stdin(16 * 1024) {
            Ok(input) => {
                let parsed = serde_json::from_str::<SubmitInput>(&input);
                input.into_bytes().fill(0);
                match parsed {
                    Ok(input) => {
                        let result = client
                            .local_bridge_submit_proposal_for_project(
                                &connection_id,
                                &input.private_key_pkcs8_hex,
                                &proposal_id,
                                &input.goal,
                                project_id.as_deref(),
                            )
                            .await;
                        input.private_key_pkcs8_hex.into_bytes().fill(0);
                        bridge_result(result)
                    }
                    Err(_) => {
                        eprintln!("invalid_local_bridge_stdin");
                        ExitCode::InvalidInvocation
                    }
                }
            }
            Err(()) => ExitCode::InvalidInvocation,
        },
        Command::BridgeProposalStatus {
            connection_id,
            proposal_id,
            project_id,
        } => match read_bridge_stdin(1024) {
            Ok(key) => {
                let result = client
                    .local_bridge_get_proposal_status_for_project(
                        &connection_id,
                        &key,
                        &proposal_id,
                        project_id.as_deref(),
                    )
                    .await;
                key.into_bytes().fill(0);
                bridge_result(result)
            }
            Err(()) => ExitCode::InvalidInvocation,
        },
        Command::BridgeCancelProposal {
            connection_id,
            proposal_id,
            project_id,
        } => match read_bridge_stdin(1024) {
            Ok(key) => {
                let result = client
                    .local_bridge_cancel_proposal_for_project(
                        &connection_id,
                        &key,
                        &proposal_id,
                        project_id.as_deref(),
                    )
                    .await;
                key.into_bytes().fill(0);
                bridge_result(result)
            }
            Err(()) => ExitCode::InvalidInvocation,
        },
        Command::BridgeHiveLifecycle {
            connection_id,
            project_id,
            operation_id,
            action,
        } => match read_bridge_stdin(1024) {
            Ok(key) => {
                let result = client
                    .local_bridge_hive_lifecycle(
                        &connection_id,
                        &key,
                        &project_id,
                        &operation_id,
                        &action,
                    )
                    .await;
                key.into_bytes().fill(0);
                bridge_result(result)
            }
            Err(()) => ExitCode::InvalidInvocation,
        },
        Command::BridgeHiveProjectSpecialists {
            connection_id,
            project_id,
            operation_id,
            action,
        } => match read_bridge_stdin(72 * 1024) {
            Ok(input) => {
                let parsed = serde_json::from_str::<SpecialistInput>(&input);
                input.into_bytes().fill(0);
                match parsed {
                    Ok(value) if value.payload.len() <= 32 * 1024 => {
                        let result = client
                            .local_bridge_hive_project_specialists(
                                &connection_id,
                                &value.private_key_pkcs8_hex,
                                &project_id,
                                &operation_id,
                                &action,
                                &value.payload,
                            )
                            .await;
                        value.private_key_pkcs8_hex.into_bytes().fill(0);
                        value.payload.into_bytes().fill(0);
                        bridge_result(result)
                    }
                    _ => ExitCode::InvalidInvocation,
                }
            }
            Err(()) => ExitCode::InvalidInvocation,
        },
        Command::BridgeHiveAutonomy {
            connection_id,
            operation_id,
            action,
            expected_settings_revision,
        } => match read_bridge_stdin(1024) {
            Ok(key) => {
                let result = client
                    .local_bridge_hive_autonomy(
                        &connection_id,
                        &key,
                        &operation_id,
                        &action,
                        expected_settings_revision,
                    )
                    .await;
                key.into_bytes().fill(0);
                bridge_result(result)
            }
            Err(()) => ExitCode::InvalidInvocation,
        },
        Command::BridgeTaskSubmit {
            connection_id,
            project_id,
            operation_id,
        } => match read_bridge_stdin(16 * 1024) {
            Ok(input) => {
                let parsed = serde_json::from_str::<SubmitInput>(&input);
                input.into_bytes().fill(0);
                match parsed {
                    Ok(input) => {
                        let result = client
                            .local_bridge_control_task_submit(
                                &connection_id,
                                &input.private_key_pkcs8_hex,
                                &project_id,
                                &operation_id,
                                &input.goal,
                            )
                            .await;
                        input.private_key_pkcs8_hex.into_bytes().fill(0);
                        input.goal.into_bytes().fill(0);
                        bridge_result(result)
                    }
                    Err(_) => ExitCode::InvalidInvocation,
                }
            }
            Err(()) => ExitCode::InvalidInvocation,
        },
        Command::BridgeTaskSubmitSelected {
            connection_id,
            project_id,
            operation_id,
        } => match read_bridge_stdin(16 * 1024) {
            Ok(input) => {
                let parsed = serde_json::from_str::<SelectedSubmitInput>(&input);
                input.into_bytes().fill(0);
                match parsed {
                    Ok(input) => {
                        let result = client
                            .local_bridge_control_task_submit_selected(
                                &connection_id,
                                &input.private_key_pkcs8_hex,
                                &project_id,
                                &operation_id,
                                &input.goal,
                                &input.settings,
                            )
                            .await;
                        input.private_key_pkcs8_hex.into_bytes().fill(0);
                        input.goal.into_bytes().fill(0);
                        bridge_result(result)
                    }
                    Err(_) => ExitCode::InvalidInvocation,
                }
            }
            Err(()) => ExitCode::InvalidInvocation,
        },
        Command::BridgeTaskStatus {
            connection_id,
            project_id,
            operation_id,
        } => match read_bridge_stdin(1024) {
            Ok(key) => {
                let result = client
                    .local_bridge_control_task_status(
                        &connection_id,
                        &key,
                        &project_id,
                        &operation_id,
                    )
                    .await;
                key.into_bytes().fill(0);
                bridge_result(result)
            }
            Err(()) => ExitCode::InvalidInvocation,
        },
        Command::BridgeTaskFollowup {
            connection_id,
            project_id,
            chat_id,
            operation_id,
            enqueue,
            expected_model,
        } => {
            if enqueue {
                match read_bridge_stdin(16 * 1024) {
                    Ok(input) => {
                        let parsed = serde_json::from_str::<SubmitInput>(&input);
                        input.into_bytes().fill(0);
                        match parsed {
                            Ok(input) => {
                                let result = client
                                    .local_bridge_control_task_followup_with_model(
                                        &connection_id,
                                        &input.private_key_pkcs8_hex,
                                        &project_id,
                                        &chat_id,
                                        &operation_id,
                                        (Some(&input.goal), expected_model.as_deref()),
                                    )
                                    .await;
                                input.private_key_pkcs8_hex.into_bytes().fill(0);
                                input.goal.into_bytes().fill(0);
                                bridge_result(result)
                            }
                            Err(_) => ExitCode::InvalidInvocation,
                        }
                    }
                    Err(()) => ExitCode::InvalidInvocation,
                }
            } else {
                match read_bridge_stdin(1024) {
                    Ok(key) => {
                        let result = client
                            .local_bridge_control_task_followup_with_model(
                                &connection_id,
                                &key,
                                &project_id,
                                &chat_id,
                                &operation_id,
                                (None, expected_model.as_deref()),
                            )
                            .await;
                        key.into_bytes().fill(0);
                        bridge_result(result)
                    }
                    Err(()) => ExitCode::InvalidInvocation,
                }
            }
        }
        Command::BridgeProjectInventory { connection_id } => match read_bridge_stdin(1024) {
            Ok(key) => {
                let result = client
                    .local_bridge_project_inventory(&connection_id, &key)
                    .await;
                key.into_bytes().fill(0);
                bridge_result(result)
            }
            Err(()) => ExitCode::InvalidInvocation,
        },
        Command::BridgeOrdinaryChatReadback {
            connection_id,
            project_id,
            mode,
            chat_id,
            task_id,
        } => match read_bridge_stdin(1024) {
            Ok(key) => {
                let result = client
                    .local_bridge_ordinary_chat_readback(
                        &connection_id,
                        &key,
                        &mode,
                        &project_id,
                        chat_id.as_deref(),
                        task_id.as_deref(),
                    )
                    .await;
                key.into_bytes().fill(0);
                bridge_result(result)
            }
            Err(()) => ExitCode::InvalidInvocation,
        },
        Command::BridgeOrdinaryProjectCreate {
            connection_id,
            operation_id,
        } => match read_bridge_stdin(8192) {
            Ok(input) => {
                let parsed = serde_json::from_str::<OrdinaryProjectCreateInput>(&input);
                input.into_bytes().fill(0);
                match parsed {
                    Ok(input) => {
                        if input.schema_version != 1 {
                            input.private_key_pkcs8_hex.into_bytes().fill(0);
                            input.project_path_intent.into_bytes().fill(0);
                            input.project_name.into_bytes().fill(0);
                            return ExitCode::InvalidInvocation;
                        }
                        let result = client
                            .local_bridge_ordinary_project_create(
                                &connection_id,
                                &input.private_key_pkcs8_hex,
                                &operation_id,
                                &input.project_path_intent,
                                &input.project_name,
                            )
                            .await;
                        input.private_key_pkcs8_hex.into_bytes().fill(0);
                        input.project_path_intent.into_bytes().fill(0);
                        input.project_name.into_bytes().fill(0);
                        bridge_result(result)
                    }
                    Err(_) => ExitCode::InvalidInvocation,
                }
            }
            Err(()) => ExitCode::InvalidInvocation,
        },
        Command::BridgeOrdinaryCreateStatus {
            connection_id,
            operation_id,
        } => match read_bridge_stdin(1024) {
            Ok(key) => {
                let result = client
                    .local_bridge_ordinary_create_status(&connection_id, &key, &operation_id)
                    .await;
                key.into_bytes().fill(0);
                bridge_result(result)
            }
            Err(()) => ExitCode::InvalidInvocation,
        },
        Command::BridgeScheduleInventory {
            connection_id,
            project_id,
        } => match read_bridge_stdin(1024) {
            Ok(key) => {
                let result = client
                    .local_bridge_schedule_inventory(&connection_id, &key, &project_id)
                    .await;
                key.into_bytes().fill(0);
                bridge_result(result)
            }
            Err(()) => ExitCode::InvalidInvocation,
        },
        Command::BridgeScheduleSetEnabled {
            connection_id,
            project_id,
            operation_id,
            schedule_id,
            expected_revision,
            enabled,
        } => match read_bridge_stdin(1024) {
            Ok(key) => {
                let result = client
                    .local_bridge_schedule_set_enabled(
                        &connection_id,
                        &key,
                        &project_id,
                        &operation_id,
                        &schedule_id,
                        &expected_revision,
                        enabled,
                    )
                    .await;
                key.into_bytes().fill(0);
                bridge_result(result)
            }
            Err(()) => ExitCode::InvalidInvocation,
        },
        Command::BridgeUpdateRequest {
            connection_id,
            operation_id,
            action,
        } => match read_bridge_stdin(1024) {
            Ok(key) => {
                let result = client
                    .local_bridge_update_request(&connection_id, &key, &operation_id, &action)
                    .await;
                key.into_bytes().fill(0);
                bridge_result(result)
            }
            Err(()) => ExitCode::InvalidInvocation,
        },
        Command::BridgeUpdateReceipt {
            connection_id,
            operation_id,
        } => match read_bridge_stdin(1024) {
            Ok(key) => {
                let result = client
                    .local_bridge_update_receipt(&connection_id, &key, &operation_id)
                    .await;
                key.into_bytes().fill(0);
                bridge_result(result)
            }
            Err(()) => ExitCode::InvalidInvocation,
        },
        Command::BridgeUiSnapshot {
            connection_id,
            operation_id,
            target,
        } => match read_bridge_stdin(1024) {
            Ok(key) => {
                let result = match target {
                    Some(evohime_cli::BridgeUiSnapshotTarget::AppWindow) => {
                        client
                            .local_bridge_ui_window_snapshot(
                                &connection_id,
                                &key,
                                &operation_id,
                                false,
                            )
                            .await
                    }
                    Some(evohime_cli::BridgeUiSnapshotTarget::AppWindowReceipt) => {
                        client
                            .local_bridge_ui_window_snapshot(
                                &connection_id,
                                &key,
                                &operation_id,
                                true,
                            )
                            .await
                    }
                    Some(evohime_cli::BridgeUiSnapshotTarget::Appearance {
                        navigation_operation_id,
                        view_generation,
                    }) => {
                        client
                            .local_bridge_ui_snapshot(
                                &connection_id,
                                &key,
                                &operation_id,
                                Some((navigation_operation_id.as_str(), view_generation.as_str())),
                            )
                            .await
                    }
                    None => {
                        client
                            .local_bridge_ui_snapshot(&connection_id, &key, &operation_id, None)
                            .await
                    }
                };
                key.into_bytes().fill(0);
                bridge_result(result)
            }
            Err(()) => ExitCode::InvalidInvocation,
        },
        Command::BridgeUiViewRequest {
            connection_id,
            operation_id,
            view,
            chat_id,
        } => match read_bridge_stdin(1024) {
            Ok(key) => {
                let result = client
                    .local_bridge_ui_view_request(
                        &connection_id,
                        &key,
                        &operation_id,
                        &view,
                        chat_id.as_deref(),
                    )
                    .await;
                key.into_bytes().fill(0);
                bridge_result(result)
            }
            Err(()) => ExitCode::InvalidInvocation,
        },
        Command::BridgeUiViewReceipt {
            connection_id,
            operation_id,
        } => match read_bridge_stdin(1024) {
            Ok(key) => {
                let result = client
                    .local_bridge_ui_view_receipt(&connection_id, &key, &operation_id)
                    .await;
                key.into_bytes().fill(0);
                bridge_result(result)
            }
            Err(()) => ExitCode::InvalidInvocation,
        },
        Command::BridgeChatLifecycle {
            connection_id,
            operation_id,
            project_id,
            chat_id,
            action,
        } => match read_bridge_stdin(1024) {
            Ok(key) => {
                let result = client
                    .local_bridge_chat_lifecycle(
                        &connection_id,
                        &key,
                        &operation_id,
                        &project_id,
                        &chat_id,
                        action.as_deref(),
                    )
                    .await;
                key.into_bytes().fill(0);
                bridge_result(result)
            }
            Err(()) => ExitCode::InvalidInvocation,
        },
        Command::Doctor { json } => windows_output::print_doctor(json),
        Command::Run {
            prompt,
            workspace,
            workflow,
            json,
            detach,
        } => run_task(&mut client, prompt, workspace, workflow, json, detach).await,
        Command::Watch { task_id, json } => {
            watch_events(&mut client, &task_id, json, approval_mode()).await
        }
        Command::Status { task_id, json } => {
            windows_controls::status(&mut client, task_id, json).await
        }
        Command::Cancel { task_id, json } => {
            windows_controls::cancel(&mut client, task_id, json).await
        }
        Command::Resume { task_id, json } => {
            watch_events(&mut client, &task_id, json, approval_mode()).await
        }
    }
}

// No workspace/project/command/approval fields in secret stdin. The optional
// public project argument is separately validated, signed and authorized by Core.
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct SubmitInput {
    private_key_pkcs8_hex: String,
    goal: String,
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct SpecialistInput {
    private_key_pkcs8_hex: String,
    payload: String,
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct SelectedSubmitInput {
    private_key_pkcs8_hex: String,
    goal: String,
    settings: serde_json::Value,
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct OrdinaryProjectCreateInput {
    schema_version: u64,
    private_key_pkcs8_hex: String,
    project_path_intent: String,
    project_name: String,
}

fn read_bridge_stdin(max_bytes: usize) -> Result<String, ()> {
    use std::io::Read;
    let mut buffer = String::new();
    if std::io::stdin()
        .lock()
        .take((max_bytes + 3) as u64)
        .read_to_string(&mut buffer)
        .is_err()
        || buffer.len() > max_bytes + 2
        || buffer.trim_end_matches(['\r', '\n']).len() > max_bytes
        || buffer.trim_end_matches(['\r', '\n']).is_empty()
    {
        buffer.into_bytes().fill(0);
        eprintln!("invalid_local_bridge_stdin");
        return Err(());
    }
    let content_length = buffer.trim_end_matches(['\r', '\n']).len();
    buffer.truncate(content_length);
    Ok(buffer)
}

fn bridge_result(result: Result<serde_json::Value, String>) -> ExitCode {
    match result {
        Ok(value) => {
            println!("{value}");
            ExitCode::Completed
        }
        Err(code) => {
            // Low-level I/O diagnostics are not bridge output.
            if !code.is_empty()
                && code.len() <= 80
                && code
                    .bytes()
                    .all(|byte| byte.is_ascii_lowercase() || byte == b'_')
            {
                eprintln!("{code}");
            } else {
                eprintln!("local_bridge_rejected_or_unavailable");
            }
            ExitCode::CoreUnavailable
        }
    }
}

#[cfg(test)]
mod bridge_input_tests {
    use super::*;

    #[test]
    fn proposal_stdin_rejects_target_and_command_fields() {
        assert!(serde_json::from_str::<SubmitInput>(
            r#"{"private_key_pkcs8_hex":"key","goal":"data"}"#
        )
        .is_ok());
        assert!(serde_json::from_str::<SubmitInput>(
            r#"{"private_key_pkcs8_hex":"key","goal":"data","project_id":"other"}"#
        )
        .is_err());
        assert!(serde_json::from_str::<SubmitInput>(
            r#"{"private_key_pkcs8_hex":"key","goal":"data","command":"run"}"#
        )
        .is_err());
    }
}
