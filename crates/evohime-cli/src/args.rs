use super::command::{Command, ParseError};
use evohime_cli_contract::{MAX_PROMPT_BYTES, MAX_RUN_ID_BYTES, MAX_WORKSPACE_BYTES};

const STDIN_PREFIX: &str = "\n\nInput from stdin:\n";

fn bounded(value: &str, max: usize) -> bool {
    !value.is_empty() && value.len() <= max && !value.bytes().any(|byte| byte.is_ascii_control())
}

fn valid_bridge_uuid(value: &str) -> bool {
    uuid::Uuid::parse_str(value).ok().is_some_and(|id| {
        id.get_version_num() == 4
            && id.get_variant() == uuid::Variant::RFC4122
            && id.to_string() == value
    })
}

fn valid_bridge_connection(value: &str) -> bool {
    value
        .strip_prefix("local-assistant-")
        .is_some_and(valid_bridge_uuid)
}

fn valid_bridge_lifecycle_chat(value: &str) -> bool {
    value
        .strip_prefix("local-assistant-chat-")
        .is_some_and(valid_bridge_uuid)
        || valid_bridge_uuid(value)
}

fn bridge_project_arg(args: &[String], start: usize) -> Result<Option<String>, ParseError> {
    match args.get(start..) {
        Some([]) => Ok(None),
        Some([flag, project])
            if flag == "--project"
                && !project.is_empty()
                && project.len() <= 128
                && !project.chars().any(char::is_control) =>
        {
            Ok(Some(project.clone()))
        }
        _ => Err(ParseError::Usage),
    }
}

fn valid_bridge_selected_model(model: &str) -> bool {
    fn part(value: &str) -> bool {
        !value.is_empty()
            && value
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'-'))
    }
    if model.len() > 256 {
        return false;
    }
    let (base, slug) = match model.split_once('@') {
        Some((base, slug)) => (base, Some(slug)),
        None => (model, None),
    };
    let Some((maker, name)) = base.split_once('/') else {
        return false;
    };
    part(maker)
        && part(name)
        && slug.is_none_or(|slug| {
            part(slug)
                && !["cheapest", "stable", "fastest"].contains(&slug.to_ascii_lowercase().as_str())
        })
}

fn valid_bridge_digest(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|byte| byte.is_ascii_digit() || matches!(byte, b'a'..=b'f'))
}

fn valid_schedule_id(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 128
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b':' | b'.'))
}

/// Parses one command and validates its bounded text arguments.
///
/// The first element is the command name. For `run`, workspace should be passed
/// explicitly when deterministic parsing is required.
pub fn parse_args(args: &[String]) -> Result<Command, ParseError> {
    let Some(command) = args.first().map(String::as_str) else {
        return Err(ParseError::Usage);
    };
    let json = args.iter().any(|arg| arg == "--json");
    match command {
        "run" => {
            let mut prompt = None;
            let mut workspace = std::env::current_dir()
                .map_err(|_| ParseError::InvalidValue)?
                .display()
                .to_string();
            let mut detach = false;
            let mut stdin_requested = false;
            let mut workflow = None;
            let mut index = 1;
            while index < args.len() {
                match args[index].as_str() {
                    "--json" => {}
                    "--detach" => detach = true,
                    "--stdin" => {
                        stdin_requested = true;
                    }
                    "--workspace" => {
                        index += 1;
                        workspace = args
                            .get(index)
                            .filter(|value| !value.starts_with('-'))
                            .cloned()
                            .ok_or(ParseError::InvalidValue)?;
                    }
                    "--workflow" => {
                        index += 1;
                        workflow = Some(
                            args.get(index)
                                .filter(|value| {
                                    !value.starts_with('-') && bounded(value, MAX_RUN_ID_BYTES)
                                })
                                .cloned()
                                .ok_or(ParseError::InvalidValue)?,
                        );
                    }
                    value if value.starts_with('-') => return Err(ParseError::UnknownOption),
                    value if prompt.is_none() => prompt = Some(value.to_string()),
                    _ => return Err(ParseError::Usage),
                }
                index += 1;
            }
            let mut prompt = prompt
                .or_else(|| workflow.as_ref().map(|id| format!("Run workflow {id}")))
                .filter(|value| bounded(value, MAX_PROMPT_BYTES))
                .ok_or(ParseError::InvalidValue)?;
            if stdin_requested {
                if workflow.is_some() {
                    return Err(ParseError::InvalidValue);
                }
                let remaining = MAX_PROMPT_BYTES
                    .checked_sub(prompt.len() + STDIN_PREFIX.len())
                    .ok_or(ParseError::InvalidValue)?;
                let stdin = std::io::stdin();
                let mut reader = stdin.lock();
                let input = crate::input::read_bounded(&mut reader, remaining)
                    .map_err(|_| ParseError::InvalidValue)?;
                if !bounded(&input, remaining) {
                    return Err(ParseError::InvalidValue);
                }
                prompt = format!("{prompt}{STDIN_PREFIX}{input}");
                if !bounded(&prompt, MAX_PROMPT_BYTES) {
                    return Err(ParseError::InvalidValue);
                }
            }
            if !bounded(&workspace, MAX_WORKSPACE_BYTES) {
                return Err(ParseError::InvalidValue);
            }
            Ok(Command::Run {
                prompt,
                workspace,
                workflow,
                json,
                detach,
            })
        }
        "status" | "watch" | "cancel" | "resume" => {
            let task_id = args
                .get(1)
                .filter(|value| bounded(value, MAX_RUN_ID_BYTES))
                .cloned()
                .ok_or(ParseError::InvalidValue)?;
            if args.iter().skip(2).any(|arg| arg != "--json") {
                return Err(ParseError::UnknownOption);
            }
            Ok(match command {
                "status" => Command::Status { task_id, json },
                "watch" => Command::Watch { task_id, json },
                "cancel" => Command::Cancel { task_id, json },
                _ => Command::Resume { task_id, json },
            })
        }
        "bridge" => match args.get(1).map(String::as_str) {
            Some("request") if args.len() == 2 => Ok(Command::BridgeRequest),
            Some("status") if args.get(2).is_some_and(|id| valid_bridge_connection(id)) => {
                Ok(Command::BridgeStatus {
                    connection_id: args[2].clone(),
                    project_id: bridge_project_arg(args, 3)?,
                })
            }
            Some("inventory") if args.len() == 3 && valid_bridge_connection(&args[2]) => {
                Ok(Command::BridgeInventory {
                    connection_id: args[2].clone(),
                })
            }
            Some(operation @ ("submit-proposal" | "proposal-status" | "cancel-proposal"))
                if args.get(2).is_some_and(|id| valid_bridge_connection(id))
                    && args.get(3).is_some_and(|id| valid_bridge_uuid(id)) =>
            {
                let connection_id = args[2].clone();
                let proposal_id = args[3].clone();
                let project_id = bridge_project_arg(args, 4)?;
                Ok(match operation {
                    "submit-proposal" => Command::BridgeSubmitProposal {
                        connection_id,
                        proposal_id,
                        project_id,
                    },
                    "proposal-status" => Command::BridgeProposalStatus {
                        connection_id,
                        proposal_id,
                        project_id,
                    },
                    _ => Command::BridgeCancelProposal {
                        connection_id,
                        proposal_id,
                        project_id,
                    },
                })
            }
            Some("hive-lifecycle")
                if args.get(2).is_some_and(|id| valid_bridge_connection(id))
                    && args.get(3).is_some_and(|id| valid_bridge_uuid(id))
                    && args
                        .get(4)
                        .is_some_and(|action| matches!(action.as_str(), "pause" | "resume")) =>
            {
                Ok(Command::BridgeHiveLifecycle {
                    connection_id: args[2].clone(),
                    operation_id: args[3].clone(),
                    action: args[4].clone(),
                    project_id: bridge_project_arg(args, 5)?.ok_or(ParseError::InvalidValue)?,
                })
            }
            Some("hive-specialists")
                if args.get(2).is_some_and(|id| valid_bridge_connection(id))
                    && args.get(3).is_some_and(|id| valid_bridge_uuid(id))
                    && args.get(4).is_some_and(|action| {
                        matches!(
                            action.as_str(),
                            "list" | "create" | "revise" | "pause" | "retire"
                        )
                    }) =>
            {
                Ok(Command::BridgeHiveProjectSpecialists {
                    connection_id: args[2].clone(),
                    operation_id: args[3].clone(),
                    action: args[4].clone(),
                    project_id: bridge_project_arg(args, 5)?.ok_or(ParseError::InvalidValue)?,
                })
            }
            Some("hive-autonomy")
                if args.len() == 6
                    && args.get(2).is_some_and(|id| valid_bridge_connection(id))
                    && args.get(3).is_some_and(|id| valid_bridge_uuid(id))
                    && args.get(4).is_some_and(|action| {
                        matches!(action.as_str(), "status" | "run" | "drain" | "stop")
                    })
                    && args
                        .get(5)
                        .is_some_and(|revision| revision.parse::<u64>().is_ok()) =>
            {
                Ok(Command::BridgeHiveAutonomy {
                    connection_id: args[2].clone(),
                    operation_id: args[3].clone(),
                    action: args[4].clone(),
                    expected_settings_revision: args[5]
                        .parse()
                        .map_err(|_| ParseError::InvalidValue)?,
                })
            }
            Some("task-submit" | "task-submit-selected" | "task-status")
                if args.get(2).is_some_and(|id| valid_bridge_connection(id))
                    && args.get(3).is_some_and(|id| valid_bridge_uuid(id)) =>
            {
                let project_id = bridge_project_arg(args, 4)?
                    .filter(|id| {
                        id.strip_prefix("shell-project-")
                            .is_some_and(valid_bridge_digest)
                    })
                    .ok_or(ParseError::InvalidValue)?;
                let connection_id = args[2].clone();
                let operation_id = args[3].clone();
                if args[1] == "task-submit" {
                    Ok(Command::BridgeTaskSubmit {
                        connection_id,
                        project_id,
                        operation_id,
                    })
                } else if args[1] == "task-submit-selected" {
                    Ok(Command::BridgeTaskSubmitSelected {
                        connection_id,
                        project_id,
                        operation_id,
                    })
                } else {
                    Ok(Command::BridgeTaskStatus {
                        connection_id,
                        project_id,
                        operation_id,
                    })
                }
            }
            Some("task-enqueue" | "task-queue-status")
                if args.len() == 8
                    && valid_bridge_connection(&args[2])
                    && valid_bridge_uuid(&args[3])
                    && args[4] == "--project"
                    && args[5]
                        .strip_prefix("shell-project-")
                        .is_some_and(valid_bridge_digest)
                    && args[6] == "--chat"
                    && args[7]
                        .strip_prefix("local-assistant-chat-")
                        .is_some_and(valid_bridge_uuid) =>
            {
                Ok(Command::BridgeTaskFollowup {
                    connection_id: args[2].clone(),
                    project_id: args[5].clone(),
                    chat_id: args[7].clone(),
                    operation_id: args[3].clone(),
                    enqueue: args[1] == "task-enqueue",
                    expected_model: None,
                })
            }
            Some("task-enqueue-selected" | "task-queue-status-selected")
                if args.len() == 10
                    && valid_bridge_connection(&args[2])
                    && valid_bridge_uuid(&args[3])
                    && args[4] == "--project"
                    && args[5]
                        .strip_prefix("shell-project-")
                        .is_some_and(valid_bridge_digest)
                    && args[6] == "--chat"
                    && args[7]
                        .strip_prefix("local-assistant-chat-")
                        .is_some_and(valid_bridge_uuid)
                    && args[8] == "--model"
                    && valid_bridge_selected_model(&args[9]) =>
            {
                Ok(Command::BridgeTaskFollowup {
                    connection_id: args[2].clone(),
                    project_id: args[5].clone(),
                    chat_id: args[7].clone(),
                    operation_id: args[3].clone(),
                    enqueue: args[1] == "task-enqueue-selected",
                    expected_model: Some(args[9].clone()),
                })
            }
            Some("project-inventory") if args.len() == 3 && valid_bridge_connection(&args[2]) => {
                Ok(Command::BridgeProjectInventory {
                    connection_id: args[2].clone(),
                })
            }
            Some("ordinary-chat-readback")
                if args.len() == 6
                    && valid_bridge_connection(&args[2])
                    && args[3] == "--project"
                    && args[4]
                        .strip_prefix("shell-project-")
                        .is_some_and(valid_bridge_digest)
                    && args[5] == "inventory" =>
            {
                Ok(Command::BridgeOrdinaryChatReadback {
                    connection_id: args[2].clone(),
                    project_id: args[4].clone(),
                    mode: "inventory".into(),
                    chat_id: None,
                    task_id: None,
                })
            }
            Some("ordinary-chat-readback")
                if args.len() == 10
                    && valid_bridge_connection(&args[2])
                    && args[3] == "--project"
                    && args[4]
                        .strip_prefix("shell-project-")
                        .is_some_and(valid_bridge_digest)
                    && args[5] == "snapshot"
                    && args[6] == "--chat"
                    && valid_bridge_uuid(&args[7])
                    && args[8] == "--task"
                    && valid_bridge_uuid(&args[9]) =>
            {
                Ok(Command::BridgeOrdinaryChatReadback {
                    connection_id: args[2].clone(),
                    project_id: args[4].clone(),
                    mode: "snapshot".into(),
                    chat_id: Some(args[7].clone()),
                    task_id: Some(args[9].clone()),
                })
            }
            Some("ordinary-project-create")
                if args.len() == 4
                    && valid_bridge_connection(&args[2])
                    && valid_bridge_uuid(&args[3]) =>
            {
                Ok(Command::BridgeOrdinaryProjectCreate {
                    connection_id: args[2].clone(),
                    operation_id: args[3].clone(),
                })
            }
            Some("ordinary-create-status")
                if args.len() == 4
                    && valid_bridge_connection(&args[2])
                    && valid_bridge_uuid(&args[3]) =>
            {
                Ok(Command::BridgeOrdinaryCreateStatus {
                    connection_id: args[2].clone(),
                    operation_id: args[3].clone(),
                })
            }
            Some("schedule-inventory")
                if args.get(2).is_some_and(|id| valid_bridge_connection(id)) =>
            {
                Ok(Command::BridgeScheduleInventory {
                    connection_id: args[2].clone(),
                    project_id: bridge_project_arg(args, 3)?.ok_or(ParseError::InvalidValue)?,
                })
            }
            Some("update-request")
                if args.len() == 5
                    && valid_bridge_connection(&args[2])
                    && valid_bridge_uuid(&args[3])
                    && matches!(args[4].as_str(), "status" | "check") =>
            {
                Ok(Command::BridgeUpdateRequest {
                    connection_id: args[2].clone(),
                    operation_id: args[3].clone(),
                    action: args[4].clone(),
                })
            }
            Some("update-receipt")
                if args.len() == 4
                    && valid_bridge_connection(&args[2])
                    && valid_bridge_uuid(&args[3]) =>
            {
                Ok(Command::BridgeUpdateReceipt {
                    connection_id: args[2].clone(),
                    operation_id: args[3].clone(),
                })
            }
            Some("ui-snapshot-request" | "ui-snapshot-receipt")
                if args.get(2).is_some_and(|id| valid_bridge_connection(id))
                    && args.get(3).is_some_and(|id| valid_bridge_uuid(id)) =>
            {
                let target = match (args[1].as_str(), args.get(4..)) {
                    ("ui-snapshot-request", Some([region])) if region == "app-window" => {
                        Some(crate::command::BridgeUiSnapshotTarget::AppWindow)
                    }
                    ("ui-snapshot-receipt", Some([region])) if region == "app-window" => {
                        Some(crate::command::BridgeUiSnapshotTarget::AppWindowReceipt)
                    }
                    ("ui-snapshot-request", Some([navigation, generation]))
                        if navigation != &args[3]
                            && valid_bridge_uuid(navigation)
                            && valid_bridge_uuid(generation) =>
                    {
                        Some(crate::command::BridgeUiSnapshotTarget::Appearance {
                            navigation_operation_id: navigation.clone(),
                            view_generation: generation.clone(),
                        })
                    }
                    ("ui-snapshot-receipt", Some([])) => None,
                    _ => return Err(ParseError::InvalidValue),
                };
                Ok(Command::BridgeUiSnapshot {
                    connection_id: args[2].clone(),
                    operation_id: args[3].clone(),
                    target,
                })
            }
            Some("chat-lifecycle-request" | "chat-lifecycle-receipt")
                if args.get(2).is_some_and(|id| valid_bridge_connection(id))
                    && args.get(3).is_some_and(|id| valid_bridge_uuid(id))
                    && args.get(4).is_some_and(|id| {
                        id.strip_prefix("shell-project-")
                            .is_some_and(valid_bridge_digest)
                    })
                    && args
                        .get(5)
                        .is_some_and(|id| valid_bridge_lifecycle_chat(id)) =>
            {
                let action = match (args[1].as_str(), args.get(6..)) {
                    ("chat-lifecycle-request", Some([action]))
                        if matches!(
                            action.as_str(),
                            "inspect" | "archive" | "unarchive" | "delete"
                        ) && (action != "delete"
                            || args[5]
                                .strip_prefix("local-assistant-chat-")
                                .is_some_and(valid_bridge_uuid)) =>
                    {
                        Some(action.clone())
                    }
                    ("chat-lifecycle-receipt", Some([])) => None,
                    _ => return Err(ParseError::InvalidValue),
                };
                Ok(Command::BridgeChatLifecycle {
                    connection_id: args[2].clone(),
                    operation_id: args[3].clone(),
                    project_id: args[4].clone(),
                    chat_id: args[5].clone(),
                    action,
                })
            }
            Some("ui-view-request")
                if args.get(2).is_some_and(|id| valid_bridge_connection(id))
                    && args.get(3).is_some_and(|id| valid_bridge_uuid(id)) =>
            {
                let (view, chat_id) = match args.get(4..) {
                    Some([view])
                        if matches!(
                            view.as_str(),
                            "scheduled" | "operations" | "listening" | "hive" | "settings"
                        ) =>
                    {
                        (view.clone(), None)
                    }
                    Some([view, flag, chat_id])
                        if matches!(view.as_str(), "chat" | "chat_context" | "chat_summary")
                            && flag == "--chat"
                            && chat_id
                                .strip_prefix("local-assistant-chat-")
                                .is_some_and(valid_bridge_uuid) =>
                    {
                        (view.clone(), Some(chat_id.clone()))
                    }
                    _ => return Err(ParseError::InvalidValue),
                };
                Ok(Command::BridgeUiViewRequest {
                    connection_id: args[2].clone(),
                    operation_id: args[3].clone(),
                    view,
                    chat_id,
                })
            }
            Some("ui-view-receipt")
                if args.len() == 4
                    && valid_bridge_connection(&args[2])
                    && valid_bridge_uuid(&args[3]) =>
            {
                Ok(Command::BridgeUiViewReceipt {
                    connection_id: args[2].clone(),
                    operation_id: args[3].clone(),
                })
            }
            Some("schedule-set-enabled")
                if args.get(2).is_some_and(|id| valid_bridge_connection(id))
                    && args.get(3).is_some_and(|id| valid_bridge_uuid(id))
                    && args.get(4).is_some_and(|id| valid_schedule_id(id))
                    && args.get(5).is_some_and(|id| valid_bridge_digest(id))
                    && args
                        .get(6)
                        .is_some_and(|enabled| matches!(enabled.as_str(), "true" | "false")) =>
            {
                Ok(Command::BridgeScheduleSetEnabled {
                    connection_id: args[2].clone(),
                    operation_id: args[3].clone(),
                    schedule_id: args[4].clone(),
                    expected_revision: args[5].clone(),
                    enabled: args[6] == "true",
                    project_id: bridge_project_arg(args, 7)?.ok_or(ParseError::InvalidValue)?,
                })
            }
            _ => Err(ParseError::Usage),
        },
        "doctor" if args.iter().skip(1).all(|arg| arg == "--json") => Ok(Command::Doctor { json }),
        _ => Err(ParseError::Usage),
    }
}

#[cfg(test)]
mod ordinary_readback_args_tests {
    use super::*;

    #[test]
    fn accepts_only_exact_inventory_and_snapshot_forms() {
        let connection = "local-assistant-aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa";
        let project = format!("shell-project-{}", "b".repeat(64));
        let chat = "cccccccc-cccc-4ccc-8ccc-cccccccccccc";
        let task = "dddddddd-dddd-4ddd-8ddd-dddddddddddd";
        let inventory = vec![
            "bridge".into(),
            "ordinary-chat-readback".into(),
            connection.into(),
            "--project".into(),
            project.clone(),
            "inventory".into(),
        ];
        assert!(
            matches!(parse_args(&inventory), Ok(Command::BridgeOrdinaryChatReadback { mode, chat_id: None, task_id: None, .. }) if mode == "inventory")
        );
        let snapshot = vec![
            "bridge".into(),
            "ordinary-chat-readback".into(),
            connection.into(),
            "--project".into(),
            project,
            "snapshot".into(),
            "--chat".into(),
            chat.into(),
            "--task".into(),
            task.into(),
        ];
        assert!(
            matches!(parse_args(&snapshot), Ok(Command::BridgeOrdinaryChatReadback { mode, chat_id: Some(_), task_id: Some(_), .. }) if mode == "snapshot")
        );
        let mut invalid = snapshot;
        invalid.push("extra".into());
        assert!(parse_args(&invalid).is_err());
    }
}
