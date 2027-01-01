use crate::{parse_args, Command, ParseError};

#[test]
fn parses_bounded_run_and_modes() {
    let args = vec![
        "run".into(),
        "hello".into(),
        "--json".into(),
        "--detach".into(),
    ];
    assert_eq!(
        parse_args(&args).unwrap(),
        Command::Run {
            prompt: "hello".into(),
            workspace: std::env::current_dir().unwrap().display().to_string(),
            workflow: None,
            json: true,
            detach: true
        }
    );
}

#[test]
fn ordinary_create_bridge_commands_are_typed_bounded_and_reject_extra_args() {
    let grant = "local-assistant-aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa";
    let operation = "bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb";
    let project = format!("shell-project-{}", "c".repeat(64));
    assert_eq!(
        parse_args(&["bridge", "ordinary-project-create", grant, operation].map(str::to_owned))
            .unwrap(),
        Command::BridgeOrdinaryProjectCreate {
            connection_id: grant.into(),
            operation_id: operation.into()
        }
    );
    assert_eq!(
        parse_args(&["bridge", "ordinary-create-status", grant, operation].map(str::to_owned))
            .unwrap(),
        Command::BridgeOrdinaryCreateStatus {
            connection_id: grant.into(),
            operation_id: operation.into()
        }
    );
    assert!(parse_args(
        &["bridge", "ordinary-project-create", grant, operation].map(str::to_owned)
    )
    .unwrap()
    .is_local_bridge());
    assert!(
        parse_args(&["bridge", "ordinary-create-status", grant, operation].map(str::to_owned))
            .unwrap()
            .is_local_bridge()
    );
    for args in [
        vec![
            "bridge",
            "ordinary-project-create",
            grant,
            operation,
            "secret",
        ],
        vec!["bridge", "ordinary-create-status", grant, "not-uuid"],
        vec![
            "bridge",
            "ordinary-create-status",
            grant,
            operation,
            "--project",
            &project,
        ],
    ] {
        assert!(parse_args(&args.into_iter().map(str::to_owned).collect::<Vec<_>>()).is_err());
    }
}

#[test]
fn parses_read_only_run_controls() {
    for (name, expected) in [
        (
            "status",
            Command::Status {
                task_id: "run-1".into(),
                json: true,
            },
        ),
        (
            "watch",
            Command::Watch {
                task_id: "run-1".into(),
                json: true,
            },
        ),
        (
            "cancel",
            Command::Cancel {
                task_id: "run-1".into(),
                json: true,
            },
        ),
        (
            "resume",
            Command::Resume {
                task_id: "run-1".into(),
                json: true,
            },
        ),
    ] {
        let args = vec![name.into(), "run-1".into(), "--json".into()];
        assert_eq!(parse_args(&args).unwrap(), expected);
    }
}

#[test]
fn rejects_option_names_as_missing_values() {
    for args in [
        vec!["run", "prompt", "--workspace", "--json"],
        vec!["run", "--workflow", "--json"],
        vec!["run", "prompt", "--workflow", "--detach"],
    ] {
        let args = args.into_iter().map(str::to_owned).collect::<Vec<_>>();
        assert_eq!(parse_args(&args), Err(ParseError::InvalidValue));
    }
}

#[test]
fn rejects_stdin_for_workflows_until_inputs_are_supported() {
    let args = ["run", "--workflow", "template-1", "--stdin"]
        .into_iter()
        .map(str::to_owned)
        .collect::<Vec<_>>();
    assert_eq!(parse_args(&args), Err(ParseError::InvalidValue));
}

#[test]
fn local_assistant_cli_never_accepts_credentials_in_arguments() {
    let strings = |items: &[&str]| {
        items
            .iter()
            .map(|item| (*item).to_owned())
            .collect::<Vec<_>>()
    };
    assert_eq!(
        parse_args(&strings(&["bridge", "request"])).unwrap(),
        Command::BridgeRequest
    );
    assert!(
        matches!(parse_args(&strings(&["bridge","status","local-assistant-aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa"])).unwrap(),
        Command::BridgeStatus { connection_id, project_id: None } if connection_id=="local-assistant-aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa")
    );
    assert!(
        matches!(parse_args(&strings(&["bridge","inventory","local-assistant-aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa"])).unwrap(),
        Command::BridgeInventory { connection_id } if connection_id=="local-assistant-aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa")
    );
    assert!(parse_args(&strings(&[
        "bridge",
        "inventory",
        "local-assistant-aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa",
        "project"
    ]))
    .is_err());
    assert!(parse_args(&strings(&["bridge", "request", "secret"])).is_err());
    assert!(parse_args(&strings(&[
        "bridge",
        "status",
        "local-assistant-aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa",
        "secret"
    ]))
    .is_err());
}

#[test]
fn local_proposal_cli_only_accepts_canonical_public_identifiers() {
    let id = "local-assistant-aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa";
    let proposal = "bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb";
    let args = |operation: &str, connection: &str, proposal: &str| {
        ["bridge", operation, connection, proposal]
            .into_iter()
            .map(str::to_owned)
            .collect::<Vec<_>>()
    };
    assert_eq!(
        parse_args(&args("submit-proposal", id, proposal)).unwrap(),
        Command::BridgeSubmitProposal {
            connection_id: id.into(),
            proposal_id: proposal.into(),
            project_id: None
        }
    );
    assert_eq!(
        parse_args(&args("proposal-status", id, proposal)).unwrap(),
        Command::BridgeProposalStatus {
            connection_id: id.into(),
            proposal_id: proposal.into(),
            project_id: None
        }
    );
    assert_eq!(
        parse_args(&args("cancel-proposal", id, proposal)).unwrap(),
        Command::BridgeCancelProposal {
            connection_id: id.into(),
            proposal_id: proposal.into(),
            project_id: None
        }
    );
    assert!(parse_args(&args("approve", id, proposal)).is_err());
    assert!(parse_args(&args("submit-proposal", id, "raw goal")).is_err());
    assert!(parse_args(&args(
        "submit-proposal",
        id,
        "BBBBBBBB-BBBB-4BBB-8BBB-BBBBBBBBBBBB"
    ))
    .is_err());
    let mut secret_arg = args("submit-proposal", id, proposal);
    secret_arg.push("secret".into());
    assert!(parse_args(&secret_arg).is_err());
}

#[test]
fn full_hive_project_targets_are_explicit_and_bounded() {
    let id = "local-assistant-aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa";
    let proposal = "bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb";
    let args = ["bridge", "status", id, "--project", "project-a"].map(str::to_owned);
    assert!(
        matches!(parse_args(&args), Ok(Command::BridgeStatus { project_id: Some(project), .. }) if project == "project-a")
    );
    for operation in ["submit-proposal", "proposal-status", "cancel-proposal"] {
        let args = ["bridge", operation, id, proposal, "--project", "project-b"].map(str::to_owned);
        assert!(parse_args(&args).unwrap().is_local_bridge());
    }
    let invalid = ["bridge", "status", id, "--project", "bad\nproject"].map(str::to_owned);
    assert!(parse_args(&invalid).is_err());
    let invalid = ["bridge", "status", id, "--project", ""].map(str::to_owned);
    assert!(parse_args(&invalid).is_err());
    let invalid = ["bridge", "inventory", id, "--project", "project-a"].map(str::to_owned);
    assert!(parse_args(&invalid).is_err());
}

#[test]
fn hive_lifecycle_cli_accepts_only_pause_resume_and_requires_project() {
    let id = "local-assistant-aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa";
    let operation = "bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb";
    let args = [
        "bridge",
        "hive-lifecycle",
        id,
        operation,
        "pause",
        "--project",
        "project-a",
    ]
    .map(str::to_owned);
    assert!(
        matches!(parse_args(&args), Ok(Command::BridgeHiveLifecycle { action, project_id, .. }) if action=="pause" && project_id=="project-a")
    );
    let invalid = [
        "bridge",
        "hive-lifecycle",
        id,
        operation,
        "start",
        "--project",
        "project-a",
    ]
    .map(str::to_owned);
    assert!(parse_args(&invalid).is_err());
    let invalid = ["bridge", "hive-lifecycle", id, operation, "resume"].map(str::to_owned);
    assert!(parse_args(&invalid).is_err());
}

#[test]
fn hive_project_specialists_cli_requires_exact_action_and_project() {
    let id = "local-assistant-aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa";
    let operation = "bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb";
    for action in ["list", "create", "revise", "pause", "retire"] {
        let args = [
            "bridge",
            "hive-specialists",
            id,
            operation,
            action,
            "--project",
            "project-a",
        ]
        .map(str::to_owned);
        assert!(
            matches!(parse_args(&args), Ok(Command::BridgeHiveProjectSpecialists { action: parsed, project_id, .. }) if parsed == action && project_id == "project-a")
        );
    }
    for args in [
        vec![
            "bridge",
            "hive-specialists",
            id,
            operation,
            "delete",
            "--project",
            "project-a",
        ],
        vec!["bridge", "hive-specialists", id, operation, "list"],
        vec![
            "bridge",
            "hive-specialists",
            id,
            "bad",
            "list",
            "--project",
            "project-a",
        ],
    ] {
        assert!(parse_args(&args.into_iter().map(str::to_owned).collect::<Vec<_>>()).is_err());
    }
}

#[test]
fn global_hive_autonomy_cli_requires_exact_operation_action_and_revision() {
    let id = "local-assistant-aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa";
    let operation = "bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb";
    for action in ["status", "run", "drain", "stop"] {
        let args = ["bridge", "hive-autonomy", id, operation, action, "7"].map(str::to_owned);
        assert!(
            matches!(parse_args(&args), Ok(Command::BridgeHiveAutonomy { action: parsed, expected_settings_revision: 7, .. }) if parsed == action)
        );
    }
    for action in ["pause", "restart", "apply"] {
        let args = ["bridge", "hive-autonomy", id, operation, action, "7"].map(str::to_owned);
        assert!(parse_args(&args).is_err());
    }
    let invalid = [
        "bridge",
        "hive-autonomy",
        id,
        operation,
        "drain",
        "revision",
    ]
    .map(str::to_owned);
    assert!(parse_args(&invalid).is_err());
    let trailing = [
        "bridge",
        "hive-autonomy",
        id,
        operation,
        "drain",
        "7",
        "extra",
    ]
    .map(str::to_owned);
    assert!(parse_args(&trailing).is_err());
}

#[test]
fn full_control_schedule_and_ordinary_task_cli_require_exact_identity() {
    let id = "local-assistant-aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa";
    let operation = "bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb";
    let ordinary = format!("shell-project-{}", "a".repeat(64));
    let revision = "b".repeat(64);
    let submit = [
        "bridge",
        "task-submit",
        id,
        operation,
        "--project",
        &ordinary,
    ]
    .map(str::to_owned);
    assert!(
        matches!(parse_args(&submit), Ok(Command::BridgeTaskSubmit { project_id, .. }) if project_id == ordinary)
    );
    let status = [
        "bridge",
        "task-status",
        id,
        operation,
        "--project",
        &ordinary,
    ]
    .map(str::to_owned);
    assert!(
        matches!(parse_args(&status), Ok(Command::BridgeTaskStatus { project_id, .. }) if project_id == ordinary)
    );
    let selected = [
        "bridge",
        "task-submit-selected",
        id,
        operation,
        "--project",
        &ordinary,
    ]
    .map(str::to_owned);
    assert!(
        matches!(parse_args(&selected), Ok(Command::BridgeTaskSubmitSelected { project_id, .. }) if project_id == ordinary)
    );
    for name in ["task-submit", "task-submit-selected", "task-status"] {
        for invalid in [
            vec!["bridge", name, id, operation, "--project", "project-a"],
            vec![
                "bridge",
                name,
                id,
                operation,
                "--project",
                &ordinary,
                "--mode",
                "full",
            ],
            vec!["bridge", name, id, "bad", "--project", &ordinary],
            vec!["bridge", name, id, operation],
        ] {
            assert!(
                parse_args(&invalid.into_iter().map(str::to_owned).collect::<Vec<_>>()).is_err()
            );
        }
    }
    let args = [
        "bridge",
        "schedule-set-enabled",
        id,
        operation,
        "schedule-1",
        &revision,
        "false",
        "--project",
        "project-a",
    ]
    .map(str::to_owned);
    assert!(matches!(
        parse_args(&args),
        Ok(Command::BridgeScheduleSetEnabled { enabled: false, .. })
    ));
    let invalid = [
        "bridge",
        "schedule-set-enabled",
        id,
        operation,
        "schedule-1",
        "bad",
        "true",
        "--project",
        "project-a",
    ]
    .map(str::to_owned);
    assert!(parse_args(&invalid).is_err());
}

#[test]
fn updater_bridge_accepts_only_status_check_and_receipt() {
    let id = "local-assistant-aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa";
    let operation = "bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb";
    for action in ["status", "check"] {
        let args = ["bridge", "update-request", id, operation, action].map(str::to_owned);
        assert!(matches!(
            parse_args(&args),
            Ok(Command::BridgeUpdateRequest { .. })
        ));
    }
    let args = ["bridge", "update-receipt", id, operation].map(str::to_owned);
    assert!(matches!(
        parse_args(&args),
        Ok(Command::BridgeUpdateReceipt { .. })
    ));
    for action in ["apply", "restart", "install", ""] {
        let args = ["bridge", "update-request", id, operation, action].map(str::to_owned);
        assert!(parse_args(&args).is_err());
    }
    let args = ["bridge", "update-receipt", id, operation, "extra"].map(str::to_owned);
    assert!(parse_args(&args).is_err());
}

#[test]
fn ui_view_bridge_accepts_only_typed_targets_and_own_receipt_identity() {
    let id = "local-assistant-aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa";
    let operation = "bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb";
    let chat_id = "local-assistant-chat-cccccccc-cccc-4ccc-8ccc-cccccccccccc";
    for view in ["scheduled", "operations", "listening", "hive", "settings"] {
        let args = ["bridge", "ui-view-request", id, operation, view].map(str::to_owned);
        assert!(matches!(
            parse_args(&args),
            Ok(Command::BridgeUiViewRequest { chat_id: None, .. })
        ));
        let extra = [
            "bridge",
            "ui-view-request",
            id,
            operation,
            view,
            "--chat",
            chat_id,
        ]
        .map(str::to_owned);
        assert!(parse_args(&extra).is_err());
    }
    for view in ["chat", "chat_context", "chat_summary"] {
        let args = [
            "bridge",
            "ui-view-request",
            id,
            operation,
            view,
            "--chat",
            chat_id,
        ]
        .map(str::to_owned);
        assert!(
            matches!(parse_args(&args), Ok(Command::BridgeUiViewRequest { chat_id: Some(value), .. }) if value == chat_id)
        );
        let missing = ["bridge", "ui-view-request", id, operation, view].map(str::to_owned);
        assert!(parse_args(&missing).is_err());
    }
    let unsupported = ["bridge", "ui-view-request", id, operation, "click"].map(str::to_owned);
    assert!(parse_args(&unsupported).is_err());
    let path = [
        "bridge",
        "ui-view-request",
        id,
        operation,
        "chat",
        "--chat",
        "C:\\private",
    ]
    .map(str::to_owned);
    assert!(parse_args(&path).is_err());
    let receipt = ["bridge", "ui-view-receipt", id, operation].map(str::to_owned);
    assert!(matches!(
        parse_args(&receipt),
        Ok(Command::BridgeUiViewReceipt { .. })
    ));
    assert!(parse_args(&receipt).unwrap().is_local_bridge());
    let extra = ["bridge", "ui-view-receipt", id, operation, "hive"].map(str::to_owned);
    assert!(parse_args(&extra).is_err());
}

#[test]
fn ui_snapshot_accepts_window_or_exact_navigation_binding_or_receipt() {
    let grant = "local-assistant-aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa";
    let operation = "bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb";
    let navigation = "cccccccc-cccc-4ccc-8ccc-cccccccccccc";
    let generation = "dddddddd-dddd-4ddd-8ddd-dddddddddddd";
    let mut window_args = [
        "bridge",
        "ui-snapshot-request",
        grant,
        operation,
        "app-window",
    ]
    .map(str::to_owned)
    .to_vec();
    assert!(matches!(
        parse_args(&window_args),
        Ok(Command::BridgeUiSnapshot {
            target: Some(crate::command::BridgeUiSnapshotTarget::AppWindow),
            ..
        })
    ));
    window_args[1] = "ui-snapshot-receipt".into();
    assert!(matches!(
        parse_args(&window_args),
        Ok(Command::BridgeUiSnapshot {
            target: Some(crate::command::BridgeUiSnapshotTarget::AppWindowReceipt),
            ..
        })
    ));
    window_args[1] = "ui-snapshot-request".into();
    window_args.pop();
    assert!(parse_args(&window_args).is_err());
    let mut args = [
        "bridge",
        "ui-snapshot-request",
        grant,
        operation,
        navigation,
        generation,
    ]
    .map(str::to_owned)
    .to_vec();
    assert!(matches!(
        parse_args(&args),
        Ok(Command::BridgeUiSnapshot {
            target: Some(crate::command::BridgeUiSnapshotTarget::Appearance {
                navigation_operation_id: nav,
                view_generation: gen,
            }),
            ..
        }) if nav == navigation && gen == generation
    ));
    args[5] = "desktop".into();
    assert!(parse_args(&args).is_err());
    args.pop();
    assert!(parse_args(&args).is_err());
    args.pop();
    args[1] = "ui-snapshot-receipt".into();
    assert!(matches!(
        parse_args(&args),
        Ok(Command::BridgeUiSnapshot { target: None, .. })
    ));
    args.push("settings".into());
    assert!(parse_args(&args).is_err());
}

#[test]
fn chat_lifecycle_parser_rejects_noncanonical_targets_and_generic_purge() {
    let id = "local-assistant-aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa";
    let operation = "bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb";
    let project = format!("shell-project-{}", "a".repeat(64));
    let chat = "local-assistant-chat-dddddddd-dddd-4ddd-8ddd-dddddddddddd";
    let mut args = [
        "bridge",
        "chat-lifecycle-request",
        id,
        operation,
        &project,
        chat,
        "archive",
    ]
    .map(str::to_owned)
    .to_vec();
    assert!(matches!(
        parse_args(&args),
        Ok(Command::BridgeChatLifecycle { action: Some(action), .. }) if action == "archive"
    ));
    args[6] = "delete".into();
    assert!(
        matches!(parse_args(&args), Ok(Command::BridgeChatLifecycle { action: Some(action), .. }) if action == "delete")
    );
    args[6] = "purge".into();
    assert!(parse_args(&args).is_err());
    args[5] = "eeeeeeee-eeee-4eee-8eee-eeeeeeeeeeee".into();
    args[6] = "archive".into();
    assert!(matches!(
        parse_args(&args),
        Ok(Command::BridgeChatLifecycle { action: Some(action), .. }) if action == "archive"
    ));
    args[6] = "delete".into();
    assert!(parse_args(&args).is_err());
    args.pop();
    args[1] = "chat-lifecycle-receipt".into();
    assert!(matches!(
        parse_args(&args),
        Ok(Command::BridgeChatLifecycle { action: None, .. })
    ));
    args[5] = "ordinary-chat".into();
    assert!(parse_args(&args).is_err());
}

#[test]
fn signed_followup_parser_requires_exact_project_chat_and_operation() {
    let grant = "local-assistant-aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa";
    let operation = "bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb";
    let project = format!("shell-project-{}", "a".repeat(64));
    let chat = "local-assistant-chat-dddddddd-dddd-4ddd-8ddd-dddddddddddd";
    let mut args = [
        "bridge",
        "task-enqueue",
        grant,
        operation,
        "--project",
        &project,
        "--chat",
        chat,
    ]
    .map(str::to_owned)
    .to_vec();
    assert!(
        matches!(parse_args(&args), Ok(Command::BridgeTaskFollowup { enqueue:true, chat_id, .. }) if chat_id==chat)
    );
    args[1] = "task-queue-status".into();
    assert!(matches!(
        parse_args(&args),
        Ok(Command::BridgeTaskFollowup { enqueue: false, .. })
    ));
    args.push("override".into());
    assert!(parse_args(&args).is_err());
    args.pop();
    args[1] = "task-enqueue-selected".into();
    args.extend(["--model".into(), "fixture/other-model".into()]);
    assert!(
        matches!(parse_args(&args), Ok(Command::BridgeTaskFollowup {enqueue:true,expected_model:Some(model),..}) if model=="fixture/other-model")
    );
    args[9] = "invalid model".into();
    assert!(parse_args(&args).is_err());
    args[9] = "fixture/model@fastest".into();
    assert!(parse_args(&args).is_err());
    args.truncate(8);
    assert!(parse_args(&args).is_err());
    args[1] = "task-queue-status".into();
    args[7] = "other-chat".into();
    assert!(parse_args(&args).is_err());
}
