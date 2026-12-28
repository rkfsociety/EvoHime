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
fn full_control_schedule_cli_requires_exact_revision_and_ordinary_tasks_are_not_exposed() {
    let id = "local-assistant-aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa";
    let operation = "bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb";
    let ordinary = format!("shell-project-{}", "a".repeat(64));
    let revision = "b".repeat(64);
    for name in ["task-submit", "task-status"] {
        let invalid = ["bridge", name, id, operation, "--project", &ordinary].map(str::to_owned);
        assert!(parse_args(&invalid).is_err());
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
