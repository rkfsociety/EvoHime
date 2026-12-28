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
        Command::BridgeStatus { connection_id } if connection_id=="local-assistant-aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa")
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
            proposal_id: proposal.into()
        }
    );
    assert_eq!(
        parse_args(&args("proposal-status", id, proposal)).unwrap(),
        Command::BridgeProposalStatus {
            connection_id: id.into(),
            proposal_id: proposal.into()
        }
    );
    assert_eq!(
        parse_args(&args("cancel-proposal", id, proposal)).unwrap(),
        Command::BridgeCancelProposal {
            connection_id: id.into(),
            proposal_id: proposal.into()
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
