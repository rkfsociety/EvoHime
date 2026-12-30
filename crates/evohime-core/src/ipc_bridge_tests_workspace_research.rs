use super::*;

#[tokio::test]
async fn serves_bounded_workspace_list_and_file_read_over_ipc() {
    let root =
        std::env::temp_dir().join(format!("evohime-ipc-workspace-root-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("src")).expect("src directory");
    std::fs::write(root.join("README.md"), "hello from workspace").expect("readme");
    let journal_path =
        std::env::temp_dir().join(format!("evohime-ipc-workspace-{}.db", std::process::id()));
    let _ = std::fs::remove_file(&journal_path);
    let bridge = IpcBridge::new(EventJournal::open(&journal_path).expect("journal opens"));
    let (mut client, server) = duplex(16 * 1024);
    let (mut server_reader, mut server_writer) = tokio::io::split(server);

    let list = generated::CommandEnvelope {
        protocol: Some(protocol()),
        request_id: "workspace-list".into(),
        client_id: "test-client".into(),
        core_instance_id: String::new(),
        session_epoch: 1,
        command: Some(generated::command_envelope::Command::ListWorkspace(
            generated::ListWorkspace {
                workspace_path: root.display().to_string(),
                relative_path: ".".into(),
                max_entries: 10,
            },
        )),
    };
    transport::write_frame(&mut client, &list.encode_to_vec())
        .await
        .expect("list writes");
    bridge
        .process_once(&mut server_reader, &mut server_writer)
        .await
        .expect("list serves");
    let response = generated::EventEnvelope::decode(
        transport::read_frame(&mut client)
            .await
            .expect("list reads")
            .as_slice(),
    )
    .expect("list event decodes");
    assert_eq!(response.event_type, "workspace.list");
    let listing: serde_json::Value = serde_json::from_slice(&response.payload).expect("list json");
    assert_eq!(listing["entries"][0]["name"], "src");

    let read = generated::CommandEnvelope {
        protocol: Some(protocol()),
        request_id: "workspace-read".into(),
        client_id: "test-client".into(),
        core_instance_id: String::new(),
        session_epoch: 1,
        command: Some(generated::command_envelope::Command::ReadWorkspaceFile(
            generated::ReadWorkspaceFile {
                workspace_path: root.display().to_string(),
                relative_path: "README.md".into(),
                max_bytes: 100,
            },
        )),
    };
    transport::write_frame(&mut client, &read.encode_to_vec())
        .await
        .expect("read writes");
    bridge
        .process_once(&mut server_reader, &mut server_writer)
        .await
        .expect("read serves");
    let response = generated::EventEnvelope::decode(
        transport::read_frame(&mut client)
            .await
            .expect("read response")
            .as_slice(),
    )
    .expect("read event decodes");
    assert_eq!(response.event_type, "workspace.file");
    let file: serde_json::Value = serde_json::from_slice(&response.payload).expect("file json");
    assert_eq!(file["content"], "hello from workspace");
    let _ = std::fs::remove_dir_all(root);
    let _ = std::fs::remove_file(journal_path);
}

#[tokio::test]
async fn terminal_requires_approval_and_denied_retry_does_not_execute() {
    let root =
        std::env::temp_dir().join(format!("evohime-ipc-terminal-root-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).expect("terminal root");
    let data_root =
        std::env::temp_dir().join(format!("evohime-ipc-terminal-data-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&data_root);
    std::fs::create_dir_all(&data_root).expect("terminal data root");
    let journal_path = data_root.join("events.db");
    let _ = std::fs::remove_file(&journal_path);
    let receipt_keys = ReceiptKeyManager::new(&data_root);
    receipt_keys.initialize().expect("receipt keys initialize");
    let journal = EventJournal::open(&journal_path).expect("journal opens");
    let (coordinator, _events) = TaskCoordinator::new_with_journal(8, None, journal.clone());
    let tools = Arc::new(ToolRegistry::bootstrap());
    let bridge = IpcBridge::with_coordinator_and_approvals(
        journal,
        coordinator,
        ApprovalCoordinator::default(),
        tools,
        None,
        None,
    );
    let task_id = uuid::Uuid::new_v4().to_string();
    let make_terminal = |approval_id: String| generated::CommandEnvelope {
        protocol: Some(protocol()),
        request_id: "terminal-request".into(),
        client_id: "test-client".into(),
        core_instance_id: String::new(),
        session_epoch: 1,
        command: Some(generated::command_envelope::Command::TerminalExecute(
            generated::TerminalExecute {
                task_id: task_id.clone(),
                workspace_path: root.display().to_string(),
                program: "git".into(),
                args: vec!["status".into()],
                cwd: String::new(),
                timeout_ms: 5_000,
                approval_id,
            },
        )),
    };
    let (mut client, server) = duplex(16 * 1024);
    let (mut server_reader, mut server_writer) = tokio::io::split(server);
    transport::write_frame(&mut client, &make_terminal(String::new()).encode_to_vec())
        .await
        .expect("terminal writes");
    bridge
        .process_once(&mut server_reader, &mut server_writer)
        .await
        .expect("approval serves");
    let approval = generated::EventEnvelope::decode(
        transport::read_frame(&mut client)
            .await
            .expect("approval reads")
            .as_slice(),
    )
    .expect("approval decodes");
    assert_eq!(approval.event_type, "approval.required");
    let approval_json =
        serde_json::from_slice::<serde_json::Value>(&approval.payload).expect("approval json");
    assert_eq!(approval_json["preview"]["kind"], "command");
    assert_eq!(approval_json["preview"]["command"], "git status");
    let approval_id = approval_json["approval_id"]
        .as_str()
        .expect("approval id")
        .to_string();

    let resolve = generated::CommandEnvelope {
        protocol: Some(protocol()),
        request_id: "resolve-terminal".into(),
        client_id: "test-client".into(),
        core_instance_id: String::new(),
        session_epoch: 1,
        command: Some(generated::command_envelope::Command::ResolveApproval(
            generated::ResolveApproval {
                approval_id: approval_id.clone(),
                granted: false,
                idempotency_key: String::new(),
                rejection_reason: String::new(),
                cancel: false,
            },
        )),
    };
    transport::write_frame(&mut client, &resolve.encode_to_vec())
        .await
        .expect("resolve writes");
    bridge
        .process_once(&mut server_reader, &mut server_writer)
        .await
        .expect("resolve serves");

    // План 08-4 acceptance: a denied approval publishes a typed
    // ApprovalDecision/Denied ledger event linked to the receipts
    // approval intent's own action_id — this is the "reject" arm of
    // "approval approve/reject/expiry".
    {
        let journal_handle = bridge.journal();
        let database = journal_handle.database().lock().await;
        let (decision_state, body_payload): (String, Vec<u8>) = database
            .connection()
            .query_row(
                "SELECT state_after, payload FROM events
                       WHERE event_type = 'ledger.approval_decision'",
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .expect("ledger.approval_decision row exists");
        assert_eq!(decision_state, "denied");
        let decision_event: execution_ledger::ExecutionEventV1 =
            serde_json::from_slice(&body_payload).expect("decision event decodes");
        let execution_ledger::ExecutionEventBody::ApprovalDecision {
            approval_intent_id,
            decision,
            ..
        } = decision_event.body
        else {
            panic!(
                "expected ApprovalDecision body, got {:?}",
                decision_event.body
            );
        };
        assert_eq!(approval_intent_id, approval_id);
        assert_eq!(decision, execution_ledger::ApprovalOutcome::Rejected);
    }

    transport::write_frame(&mut client, &make_terminal(approval_id).encode_to_vec())
        .await
        .expect("retry writes");
    bridge
        .process_once(&mut server_reader, &mut server_writer)
        .await
        .expect("retry serves");
    let result = generated::EventEnvelope::decode(
        transport::read_frame(&mut client)
            .await
            .expect("result reads")
            .as_slice(),
    )
    .expect("result decodes");
    assert_eq!(result.event_type, "terminal.result");
    let result_json: serde_json::Value =
        serde_json::from_slice(&result.payload).expect("result json");
    assert_eq!(result_json["ok"], false);
    assert_eq!(result_json["error_code"], "approval_denied");
    assert!(result_json.get("error").is_none());
    let _ = std::fs::remove_dir_all(root);
    let _ = std::fs::remove_dir_all(data_root);
}

/// План 08-4 acceptance: the third arm of "approval approve/reject/
/// expiry". A retry that arrives after the approval window closed must
/// be refused by `grant_approval`'s own deadline check (not by a new
/// check invented here) and publish a typed `ApprovalDecision/Expired`
/// ledger event before the error propagates. The deadline is forced
/// into the past directly in `receipt_approval_intents` — waiting out
/// the real 10-minute TTL is not a workable test.
#[tokio::test]
async fn expired_approval_publishes_ledger_decision_and_refuses_the_retry() {
    let root = std::env::temp_dir().join(format!(
        "evohime-ipc-terminal-expiry-root-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).expect("terminal root");
    let data_root = std::env::temp_dir().join(format!(
        "evohime-ipc-terminal-expiry-data-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&data_root);
    std::fs::create_dir_all(&data_root).expect("terminal data root");
    let journal_path = data_root.join("events.db");
    let _ = std::fs::remove_file(&journal_path);
    let receipt_keys = ReceiptKeyManager::new(&data_root);
    receipt_keys.initialize().expect("receipt keys initialize");
    let journal = EventJournal::open(&journal_path).expect("journal opens");
    let (coordinator, _events) = TaskCoordinator::new_with_journal(8, None, journal.clone());
    let tools = Arc::new(ToolRegistry::bootstrap());
    let bridge = IpcBridge::with_coordinator_and_approvals(
        journal.clone(),
        coordinator,
        ApprovalCoordinator::default(),
        tools,
        None,
        None,
    );
    let task_id = uuid::Uuid::new_v4().to_string();
    let make_terminal = |approval_id: String| generated::CommandEnvelope {
        protocol: Some(protocol()),
        request_id: "terminal-request".into(),
        client_id: "test-client".into(),
        core_instance_id: String::new(),
        session_epoch: 1,
        command: Some(generated::command_envelope::Command::TerminalExecute(
            generated::TerminalExecute {
                task_id: task_id.clone(),
                workspace_path: root.display().to_string(),
                program: "git".into(),
                args: vec!["status".into()],
                cwd: String::new(),
                timeout_ms: 5_000,
                approval_id,
            },
        )),
    };
    let (mut client, server) = duplex(16 * 1024);
    let (mut server_reader, mut server_writer) = tokio::io::split(server);
    transport::write_frame(&mut client, &make_terminal(String::new()).encode_to_vec())
        .await
        .expect("terminal writes");
    bridge
        .process_once(&mut server_reader, &mut server_writer)
        .await
        .expect("approval serves");
    let approval = generated::EventEnvelope::decode(
        transport::read_frame(&mut client)
            .await
            .expect("approval reads")
            .as_slice(),
    )
    .expect("approval decodes");
    let approval_json =
        serde_json::from_slice::<serde_json::Value>(&approval.payload).expect("approval json");
    let approval_id = approval_json["approval_id"]
        .as_str()
        .expect("approval id")
        .to_string();

    // Force the approval window into the past — same-process retries
    // hit the monotonic-clock branch of `grant_approval`'s deadline
    // check, so backdating `deadline_monotonic_ms` is what actually
    // exercises it (backdating `expires_at_ms` alone would not, since
    // the boot id matches).
    {
        let database = journal.database().lock().await;
        let changed = database
                .connection()
                .execute(
                    "UPDATE receipt_approval_intents SET deadline_monotonic_ms = 0 WHERE approval_id = ?1",
                    [&approval_id],
                )
                .expect("deadline backdates");
        assert_eq!(changed, 1, "the approval intent row must exist");
    }

    transport::write_frame(
        &mut client,
        &make_terminal(approval_id.clone()).encode_to_vec(),
    )
    .await
    .expect("retry writes");
    bridge
        .process_once(&mut server_reader, &mut server_writer)
        .await
        .expect_err("an expired approval must refuse the retry");

    let journal_handle = bridge.journal();
    let database = journal_handle.database().lock().await;
    let (decision_state, body_payload): (String, Vec<u8>) = database
        .connection()
        .query_row(
            "SELECT state_after, payload FROM events
                   WHERE event_type = 'ledger.approval_decision'",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .expect("ledger.approval_decision row exists");
    assert_eq!(decision_state, "timed_out");
    let decision_event: execution_ledger::ExecutionEventV1 =
        serde_json::from_slice(&body_payload).expect("decision event decodes");
    let execution_ledger::ExecutionEventBody::ApprovalDecision {
        approval_intent_id,
        decision,
        ..
    } = decision_event.body
    else {
        panic!(
            "expected ApprovalDecision body, got {:?}",
            decision_event.body
        );
    };
    assert_eq!(approval_intent_id, approval_id);
    assert_eq!(decision, execution_ledger::ApprovalOutcome::Expired);
    drop(database);

    let _ = std::fs::remove_dir_all(root);
    let _ = std::fs::remove_dir_all(data_root);
}

/// План 08-4 acceptance: "action → tool call → observation → successful
/// typed receipt linked to signed receipts_v1". A real terminal
/// execution, approved and run through `dispatch_terminal_execute`, must
/// leave a typed `ledger.tool_call` (Running) followed by a typed
/// `ledger.tool_receipt` (Succeeded) under the same `action_id` — and
/// that receipt event's `receipt_hash` must resolve to an actual signed
/// row in `receipt_records`, not just a plausible-looking string.
#[test]
fn approved_terminal_execute_links_ledger_receipt_to_signed_receipts_v1() {
    std::thread::Builder::new()
        .name("evohime-ipc-terminal-linkage-test".into())
        .stack_size(32 * 1024 * 1024)
        .spawn(|| {
            tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .expect("test runtime builds")
                .block_on(
                    approved_terminal_execute_links_ledger_receipt_to_signed_receipts_v1_inner(),
                );
        })
        .expect("test thread starts")
        .join()
        .expect("test thread completes");
}

async fn approved_terminal_execute_links_ledger_receipt_to_signed_receipts_v1_inner() {
    let root = std::env::temp_dir().join(format!(
        "evohime-ipc-terminal-linkage-root-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).expect("terminal root");
    std::process::Command::new("git")
        .arg("init")
        .arg(&root)
        .output()
        .expect("git init runs");
    let data_root = std::env::temp_dir().join(format!(
        "evohime-ipc-terminal-linkage-data-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&data_root);
    std::fs::create_dir_all(&data_root).expect("terminal data root");
    let journal_path = data_root.join("events.db");
    let _ = std::fs::remove_file(&journal_path);
    let receipt_keys = ReceiptKeyManager::new(&data_root);
    receipt_keys.initialize().expect("receipt keys initialize");
    let journal = EventJournal::open(&journal_path).expect("journal opens");
    let (coordinator, _events) = TaskCoordinator::new_with_journal(8, None, journal.clone());
    let tools = Arc::new(ToolRegistry::bootstrap());
    let bridge = IpcBridge::with_coordinator_and_approvals(
        journal.clone(),
        coordinator,
        ApprovalCoordinator::default(),
        tools,
        None,
        None,
    );
    let task_id = uuid::Uuid::new_v4().to_string();
    let make_terminal = |approval_id: String| generated::CommandEnvelope {
        protocol: Some(protocol()),
        request_id: "terminal-request".into(),
        client_id: "test-client".into(),
        core_instance_id: String::new(),
        session_epoch: 1,
        command: Some(generated::command_envelope::Command::TerminalExecute(
            generated::TerminalExecute {
                task_id: task_id.clone(),
                workspace_path: root.display().to_string(),
                program: "git".into(),
                args: vec!["status".into()],
                cwd: String::new(),
                timeout_ms: 5_000,
                approval_id,
            },
        )),
    };
    let (mut client, server) = duplex(16 * 1024);
    let (mut server_reader, mut server_writer) = tokio::io::split(server);
    transport::write_frame(&mut client, &make_terminal(String::new()).encode_to_vec())
        .await
        .expect("terminal writes");
    bridge
        .process_once(&mut server_reader, &mut server_writer)
        .await
        .expect("approval serves");
    let approval = generated::EventEnvelope::decode(
        transport::read_frame(&mut client)
            .await
            .expect("approval reads")
            .as_slice(),
    )
    .expect("approval decodes");
    let approval_json =
        serde_json::from_slice::<serde_json::Value>(&approval.payload).expect("approval json");
    let approval_id = approval_json["approval_id"]
        .as_str()
        .expect("approval id")
        .to_string();

    let resolve = generated::CommandEnvelope {
        protocol: Some(protocol()),
        request_id: "resolve-terminal".into(),
        client_id: "test-client".into(),
        core_instance_id: String::new(),
        session_epoch: 1,
        command: Some(generated::command_envelope::Command::ResolveApproval(
            generated::ResolveApproval {
                approval_id: approval_id.clone(),
                granted: true,
                idempotency_key: String::new(),
                rejection_reason: String::new(),
                cancel: false,
            },
        )),
    };
    transport::write_frame(&mut client, &resolve.encode_to_vec())
        .await
        .expect("resolve writes");
    bridge
        .process_once(&mut server_reader, &mut server_writer)
        .await
        .expect("resolve serves");

    // План 08-4 acceptance: a granted approval publishes a typed
    // ApprovalDecision/Approved ledger event — the "approve" arm of
    // "approval approve/reject/expiry" — before the retried execution
    // publishes its own ToolCall/ToolReceipt pair below.
    {
        let database = journal.database().lock().await;
        let (decision_state, body_payload): (String, Vec<u8>) = database
            .connection()
            .query_row(
                "SELECT state_after, payload FROM events
                       WHERE event_type = 'ledger.approval_decision'",
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .expect("ledger.approval_decision row exists");
        assert_eq!(decision_state, "running");
        let decision_event: execution_ledger::ExecutionEventV1 =
            serde_json::from_slice(&body_payload).expect("decision event decodes");
        let execution_ledger::ExecutionEventBody::ApprovalDecision {
            approval_intent_id,
            decision,
            ..
        } = decision_event.body
        else {
            panic!(
                "expected ApprovalDecision body, got {:?}",
                decision_event.body
            );
        };
        assert_eq!(approval_intent_id, approval_id);
        assert_eq!(decision, execution_ledger::ApprovalOutcome::Approved);
    }

    transport::write_frame(&mut client, &make_terminal(approval_id).encode_to_vec())
        .await
        .expect("retry writes");
    bridge
        .process_once(&mut server_reader, &mut server_writer)
        .await
        .expect("retry serves");
    let result = generated::EventEnvelope::decode(
        transport::read_frame(&mut client)
            .await
            .expect("result reads")
            .as_slice(),
    )
    .expect("result decodes");
    assert_eq!(result.event_type, "terminal.result");
    let result_json: serde_json::Value =
        serde_json::from_slice(&result.payload).expect("result json");
    assert_eq!(
        result_json["ok"], true,
        "git status in a real repo must succeed: {result_json}"
    );

    let database = journal.database().lock().await;
    let (tool_call_action_id, tool_call_state): (String, String) = database
        .connection()
        .query_row(
            "SELECT action_id, state_after FROM events WHERE event_type = 'ledger.tool_call'",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .expect("ledger.tool_call row exists");
    assert_eq!(tool_call_state, "running");

    // The "observation" link of "action → tool call → observation →
    // receipt" — must exist under the same action_id, between the call
    // and the receipt.
    let (observation_action_id, observation_payload): (String, Vec<u8>) = database
        .connection()
        .query_row(
            "SELECT action_id, payload FROM events WHERE event_type = 'ledger.observation'",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .expect("ledger.observation row exists");
    assert_eq!(observation_action_id, tool_call_action_id);
    let observation_event: execution_ledger::ExecutionEventV1 =
        serde_json::from_slice(&observation_payload).expect("observation event decodes");
    assert!(matches!(
        observation_event.body,
        execution_ledger::ExecutionEventBody::Observation { .. }
    ));

    let (receipt_action_id, receipt_state, receipt_payload): (String, String, Vec<u8>) = database
        .connection()
        .query_row(
            "SELECT action_id, state_after, payload FROM events
                       WHERE event_type = 'ledger.tool_receipt'",
            [],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .expect("ledger.tool_receipt row exists");
    assert_eq!(receipt_state, "succeeded");
    assert_eq!(
        receipt_action_id, tool_call_action_id,
        "tool_call and tool_receipt must share the same action_id"
    );
    let receipt_event: execution_ledger::ExecutionEventV1 =
        serde_json::from_slice(&receipt_payload).expect("receipt event decodes");
    let execution_ledger::ExecutionEventBody::ToolReceipt {
        receipt_action_id: body_action_id,
        receipt_hash,
    } = receipt_event.body
    else {
        panic!("expected ToolReceipt body, got {:?}", receipt_event.body);
    };
    assert_eq!(body_action_id, receipt_action_id);

    // The linkage is only real if that hash resolves to an actual signed
    // row — not merely a string that looks like one.
    let signed_action_id: String = database
        .connection()
        .query_row(
            "SELECT action_id FROM receipt_records WHERE receipt_hash = ?1",
            [&receipt_hash],
            |row| row.get(0),
        )
        .expect("receipt_hash resolves to a real receipt_records row");
    assert_eq!(signed_action_id, receipt_action_id);
    use crate::receipt_trace::{freeze_terminal_attempt, terminal_contract};
    use evohime_service_contract::execution_trace_evaluation::{
        TraceAssertionRule, TraceEvaluationError, TraceEvaluationOutcome,
    };
    let frozen = freeze_terminal_attempt(
        &*database,
        &bridge.receipt_keys,
        &task_id,
        &receipt_action_id,
    )
    .unwrap();
    let mut contract = terminal_contract();
    let report = frozen.evaluate(&contract).unwrap();
    assert_eq!(report.outcome, TraceEvaluationOutcome::Passed);
    assert_eq!(report, frozen.evaluate(&contract).unwrap());
    assert!(!serde_json::to_string(&report).unwrap().contains("git"));
    assert_eq!(
        freeze_terminal_attempt(
            &*database,
            &bridge.receipt_keys,
            "unrelated",
            &receipt_action_id
        )
        .unwrap_err(),
        TraceEvaluationError::IncompleteTrace
    );
    contract.assertions[0].rule = TraceAssertionRule::ExactCallDigests {
        digests: vec!["0".repeat(64)],
    };
    assert_eq!(
        frozen.evaluate(&contract).unwrap().outcome,
        TraceEvaluationOutcome::Failed
    );
    contract.assertions[0].rule = TraceAssertionRule::ExactToolSequence {
        tool_ids: vec!["read".into()],
    };
    assert_eq!(
        frozen.evaluate(&contract).unwrap().outcome,
        TraceEvaluationOutcome::Failed
    );

    let connection = database.connection();
    let effect: String = connection
        .query_row(
            "SELECT dispatch_effect_id FROM receipt_actions WHERE action_id=?1",
            [&receipt_action_id],
            |row| row.get(0),
        )
        .unwrap();
    assert_ne!(effect, receipt_action_id);
    assert_eq!(receipt_event.effect_id.as_deref(), Some(effect.as_str()));
    assert_eq!(
        observation_event.effect_id.as_deref(),
        Some(effect.as_str())
    );
    assert_eq!(report.assertions.len(), 3);

    let capture = || {
        freeze_terminal_attempt(
            &*database,
            &bridge.receipt_keys,
            &task_id,
            &receipt_action_id,
        )
    };
    connection
        .execute(
            "UPDATE receipt_actions SET dispatch_effect_id=?1 WHERE action_id=?2",
            [uuid::Uuid::now_v7().to_string(), receipt_action_id.clone()],
        )
        .unwrap();
    assert_eq!(
        capture().unwrap_err(),
        TraceEvaluationError::InvalidEventShape
    );
    connection
        .execute(
            "UPDATE receipt_actions SET dispatch_effect_id=?1 WHERE action_id=?2",
            [&effect, &receipt_action_id],
        )
        .unwrap();
    let envelope: Vec<u8> = connection
        .query_row(
            "SELECT canonical_envelope FROM receipt_records WHERE receipt_hash=?1",
            [&receipt_hash],
            |row| row.get(0),
        )
        .unwrap();
    connection
        .execute(
            "UPDATE receipt_records SET canonical_envelope=?1 WHERE receipt_hash=?2",
            rusqlite::params![b"{}".as_slice(), receipt_hash],
        )
        .unwrap();
    assert_eq!(
        capture().unwrap_err(),
        TraceEvaluationError::InvalidEventShape
    );
    connection
        .execute(
            "UPDATE receipt_records SET canonical_envelope=?1 WHERE receipt_hash=?2",
            rusqlite::params![envelope, receipt_hash],
        )
        .unwrap();
    assert_eq!(
        capture().unwrap().evaluate(&terminal_contract()).unwrap(),
        report
    );

    // Loss of a decision must invalidate a fresh capture, never mutate a frozen one.
    database
        .connection()
        .execute(
            "DELETE FROM events WHERE event_type='ledger.approval_decision' AND action_id=?1",
            [&receipt_action_id],
        )
        .unwrap();
    assert_eq!(
        freeze_terminal_attempt(
            &*database,
            &bridge.receipt_keys,
            &task_id,
            &receipt_action_id
        )
        .unwrap_err(),
        TraceEvaluationError::ApprovalEffectOrderViolation
    );
    assert_eq!(report, frozen.evaluate(&terminal_contract()).unwrap());
    drop(database);

    let _ = std::fs::remove_dir_all(root);
    let _ = std::fs::remove_dir_all(data_root);
}

#[test]
fn reconciliation_command_executes_only_new_read_only_action() {
    std::thread::Builder::new()
        .name("evohime-ipc-reconciliation-test".into())
        .stack_size(32 * 1024 * 1024)
        .spawn(|| {
            tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .expect("test runtime builds")
                .block_on(reconciliation_command_executes_only_new_read_only_action_inner());
        })
        .expect("test thread starts")
        .join()
        .expect("test thread completes");
}

async fn reconciliation_command_executes_only_new_read_only_action_inner() {
    let root =
        std::env::temp_dir().join(format!("evohime-ipc-reconcile-root-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).expect("reconcile root");
    std::fs::write(root.join("observed.txt"), "observed state\n").expect("observed file");
    let data_root =
        std::env::temp_dir().join(format!("evohime-ipc-reconcile-data-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&data_root);
    std::fs::create_dir_all(&data_root).expect("reconcile data root");
    let journal_path = data_root.join("events.db");
    let keys = ReceiptKeyManager::new(&data_root);
    keys.initialize().expect("keys initialize");
    let journal = EventJournal::open(&journal_path).expect("journal opens");
    let (coordinator, _events) = TaskCoordinator::new_with_journal(8, None, journal.clone());
    let bridge = IpcBridge::with_coordinator_and_approvals(
        journal.clone(),
        coordinator,
        ApprovalCoordinator::default(),
        Arc::new(ToolRegistry::bootstrap()),
        None,
        None,
    );
    let task_id = uuid::Uuid::new_v4();
    let old_action_id = uuid::Uuid::now_v7();
    {
        let mut database = journal.database().lock().await;
        let signer = crate::CoreReceiptSigner(Arc::new(keys));
        let mut runtime =
            evohime_receipts::runtime::ReceiptRuntime::new(database.connection_mut(), &signer)
                .unwrap();
        let old_request = evohime_receipts::runtime::ActionRequest {
            action_id: old_action_id,
            task_id: task_id.to_string(),
            run_id: task_id.to_string(),
            tool_name: "bash".into(),
            policy_id: "permission:ShellExecute".into(),
            normalized_scope: "workspace".into(),
            input: serde_json::json!({"program":"echo","args":[]}),
            policy_decision: evohime_receipts::runtime::PolicyDecision::Allow,
            approval_id: None,
            parent_approval_ref: None,
            preview: "old mutation".into(),
        };
        runtime.prepare(old_request).unwrap();
        runtime.mark_started(old_action_id).unwrap();
        runtime.mark_returned(old_action_id).unwrap();
        runtime
            .mark_pending_recovery(old_action_id, "unknown")
            .unwrap();
    }
    let command = generated::CommandEnvelope {
        protocol: Some(protocol()),
        request_id: "reconcile-read-only".into(),
        client_id: "test-client".into(),
        core_instance_id: String::new(),
        session_epoch: 1,
        command: Some(
            generated::command_envelope::Command::ReconcilePendingReceiptAction(
                generated::ReconcilePendingReceiptAction {
                    old_action_id: old_action_id.to_string(),
                    tool_name: "read".into(),
                    input_json: r#"{"path":"observed.txt"}"#.into(),
                    workspace_path: root.display().to_string(),
                },
            ),
        ),
    };
    let (mut client, server) = duplex(16 * 1024);
    let (mut server_reader, mut server_writer) = tokio::io::split(server);
    transport::write_frame(&mut client, &command.encode_to_vec())
        .await
        .unwrap();
    bridge
        .process_once(&mut server_reader, &mut server_writer)
        .await
        .unwrap();
    let response = generated::EventEnvelope::decode(
        transport::read_frame(&mut client).await.unwrap().as_slice(),
    )
    .unwrap();
    assert_eq!(response.event_type, "receipt.reconciliation");
    let payload: serde_json::Value = serde_json::from_slice(&response.payload).unwrap();
    assert_eq!(payload["ok"], true);
    assert_eq!(payload["status"], "succeeded");
    assert_ne!(payload["action_id"], old_action_id.to_string());
    let _ = std::fs::remove_dir_all(&root);
    let _ = std::fs::remove_dir_all(&data_root);
}

#[tokio::test]
async fn serves_bounded_git_status_and_diff_through_core_tools() {
    let root = std::env::temp_dir().join(format!("evohime-ipc-git-root-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).expect("git root");
    let status = std::process::Command::new("git")
        .args(["init"])
        .current_dir(&root)
        .status()
        .expect("git init starts");
    assert!(status.success());
    std::fs::write(root.join("notes.txt"), "hello\n").expect("notes");
    let status = std::process::Command::new("git")
        .args(["add", "notes.txt"])
        .current_dir(&root)
        .status()
        .expect("git add starts");
    assert!(status.success());
    std::fs::write(root.join("notes.txt"), "hello\nworld\n").expect("changed notes");
    let journal_path =
        std::env::temp_dir().join(format!("evohime-ipc-git-{}.db", std::process::id()));
    let _ = std::fs::remove_file(&journal_path);
    let journal = EventJournal::open(&journal_path).expect("journal opens");
    let (coordinator, _events) = TaskCoordinator::new_with_journal(8, None, journal.clone());
    let tools = Arc::new(ToolRegistry::bootstrap());
    let bridge = IpcBridge::with_coordinator_and_approvals(
        journal,
        coordinator,
        ApprovalCoordinator::default(),
        tools,
        None,
        None,
    );

    let status_payload = bridge
        .dispatch_git_read(
            root.display().to_string(),
            "git_status",
            serde_json::Value::Null,
            128,
        )
        .await
        .expect("git status reads");
    let status_json: serde_json::Value =
        serde_json::from_slice(&status_payload).expect("status json");
    assert!(status_json["output"]
        .as_str()
        .unwrap()
        .contains("notes.txt"));
    assert_eq!(status_json["truncated"], false);

    let diff_payload = bridge
        .dispatch_git_read(
            root.display().to_string(),
            "git_diff",
            serde_json::json!({"path": "notes.txt"}),
            8,
        )
        .await
        .expect("git diff reads");
    let diff_json: serde_json::Value = serde_json::from_slice(&diff_payload).expect("diff json");
    assert_eq!(diff_json["max_bytes"], 8);
    assert_eq!(diff_json["truncated"], true);

    let _ = std::fs::remove_dir_all(root);
    let _ = std::fs::remove_file(journal_path);
}

#[tokio::test]
async fn git_read_failure_is_an_error_response_and_not_a_connection_drop() {
    // A workspace that is not a git repository used to turn the tool error
    // into a frame error, which killed the IPC connection and pushed the
    // shell into a reconnect loop. The read must instead answer with an
    // error payload the client can render while the connection stays alive.
    let root = std::env::temp_dir().join(format!("evohime-ipc-git-missing-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).expect("workspace root");
    let journal_path =
        std::env::temp_dir().join(format!("evohime-ipc-git-missing-{}.db", std::process::id()));
    let _ = std::fs::remove_file(&journal_path);
    let journal = EventJournal::open(&journal_path).expect("journal opens");
    let (coordinator, _events) = TaskCoordinator::new_with_journal(8, None, journal.clone());
    let tools = Arc::new(ToolRegistry::bootstrap());
    let bridge = IpcBridge::with_coordinator_and_approvals(
        journal,
        coordinator,
        ApprovalCoordinator::default(),
        tools,
        None,
        None,
    );

    let payload = bridge
        .dispatch_git_read(
            root.display().to_string(),
            "git_status",
            serde_json::Value::Null,
            128,
        )
        .await
        .expect("a failed git read still answers instead of dropping the frame");
    let json: serde_json::Value = serde_json::from_slice(&payload).expect("error json");
    assert_eq!(json["error_code"], "invalid_input");
    let error_message = json["structured"]["error_message"]
        .as_str()
        .unwrap_or_default();
    assert!(
        error_message
            .to_ascii_lowercase()
            .contains("not a git repository"),
        "the diagnostic explains the Git workspace error: {json}"
    );
    assert_eq!(json["structured"]["error_code"], "invalid_input");
    assert_eq!(json["truncated"], false);

    let _ = std::fs::remove_dir_all(root);
    let _ = std::fs::remove_file(journal_path);
}

#[tokio::test]
async fn conversation_event_log_ipc_pages_and_live_events_are_typed_and_redacted() {
    let directory = tempfile::tempdir().expect("temp directory");
    let path = directory.path().join("conversation-ipc.db");
    let journal = EventJournal::open(&path).expect("journal opens");
    journal
        .accept_conversation_message(
            "conversation-1",
            "workspace-1",
            "task-1",
            "client-1",
            "token sk-12345678901234567890",
        )
        .await
        .expect("message accepts");
    let bridge = IpcBridge::new(journal);
    let subscription: ConversationSubscription = Arc::new(tokio::sync::RwLock::new(None));
    let page = bridge
        .dispatch_conversation_event_log(
            generated::ConversationEventLogRequest {
                schema_version: 1,
                conversation_id: "conversation-1".into(),
                before_sequence: 0,
                after_sequence: 0,
                use_before_sequence: false,
                use_after_sequence: true,
                limit: 20,
                kinds_filter: Vec::new(),
            },
            "subscribed",
            Some(&subscription),
        )
        .await;
    assert!(page.error_code.is_empty());
    assert_eq!(page.events.len(), 1);
    assert_eq!(page.events[0].sequence, 1);
    assert_eq!(page.events[0].client_message_id, "client-1");
    assert!(
        !String::from_utf8_lossy(&page.events[0].payload_json).contains("sk-12345678901234567890")
    );

    let (mut client, mut server) = duplex(64 * 1024);
    bridge
        .push_journal_tail(&mut server, 0, Some(&subscription))
        .await
        .expect("live tail writes");
    let frame = transport::read_frame(&mut client)
        .await
        .expect("live frame reads");
    let envelope = generated::EventEnvelope::decode(frame.as_slice()).expect("live frame decodes");
    let Some(generated::event_envelope::Event::ConversationEventLog(live)) = envelope.event else {
        panic!("typed conversation event missing");
    };
    assert_eq!(live.operation, "live");
    assert_eq!(live.events[0].event_id, page.events[0].event_id);
}

#[tokio::test]
async fn conversation_live_subscriptions_are_per_connection() {
    let directory = tempfile::tempdir().expect("temp directory");
    let journal =
        EventJournal::open(directory.path().join("subscriptions.db")).expect("journal opens");
    for (conversation_id, task_id, client_message_id, prompt) in [
        ("conversation-1", "task-1", "client-1", "first"),
        ("conversation-2", "task-2", "client-2", "second"),
    ] {
        journal
            .accept_conversation_message(
                conversation_id,
                "workspace-1",
                task_id,
                client_message_id,
                prompt,
            )
            .await
            .expect("message accepts");
    }
    let bridge = IpcBridge::new(journal);
    let first: ConversationSubscription = Arc::new(tokio::sync::RwLock::new(None));
    let second: ConversationSubscription = Arc::new(tokio::sync::RwLock::new(None));
    for (subscription, conversation_id) in [(&first, "conversation-1"), (&second, "conversation-2")]
    {
        let page = bridge
            .dispatch_conversation_event_log(
                generated::ConversationEventLogRequest {
                    schema_version: 1,
                    conversation_id: conversation_id.into(),
                    before_sequence: 0,
                    after_sequence: 0,
                    use_before_sequence: false,
                    use_after_sequence: true,
                    limit: 20,
                    kinds_filter: Vec::new(),
                },
                "subscribed",
                Some(subscription),
            )
            .await;
        assert!(page.error_code.is_empty());
        assert_eq!(page.events.len(), 1);
    }

    let (mut client_one, mut server_one) = duplex(64 * 1024);
    let (mut client_two, mut server_two) = duplex(64 * 1024);
    bridge
        .push_journal_tail(&mut server_one, 0, Some(&first))
        .await
        .expect("first tail writes");
    bridge
        .push_journal_tail(&mut server_two, 0, Some(&second))
        .await
        .expect("second tail writes");

    let first_event = generated::EventEnvelope::decode(
        transport::read_frame(&mut client_one)
            .await
            .expect("first live frame reads")
            .as_slice(),
    )
    .expect("first live frame decodes");
    let second_event = generated::EventEnvelope::decode(
        transport::read_frame(&mut client_two)
            .await
            .expect("second live frame reads")
            .as_slice(),
    )
    .expect("second live frame decodes");
    let Some(generated::event_envelope::Event::ConversationEventLog(first_page)) =
        first_event.event
    else {
        panic!("first live conversation event missing");
    };
    let Some(generated::event_envelope::Event::ConversationEventLog(second_page)) =
        second_event.event
    else {
        panic!("second live conversation event missing");
    };
    assert_eq!(first_page.conversation_id, "conversation-1");
    assert_eq!(first_page.events.len(), 1);
    assert_eq!(first_page.events[0].task_id, "task-1");
    assert_eq!(second_page.conversation_id, "conversation-2");
    assert_eq!(second_page.events.len(), 1);
    assert_eq!(second_page.events[0].task_id, "task-2");
}

#[tokio::test]
async fn start_task_retry_is_idempotent_and_conflict_returns_typed_non_success() {
    let path = std::env::temp_dir().join(format!(
        "evohime-ipc-conversation-start-{}-{}.db",
        std::process::id(),
        uuid::Uuid::now_v7()
    ));
    let journal = EventJournal::open(&path).expect("journal opens");
    let (coordinator, mut events) = TaskCoordinator::new_with_journal(16, None, journal.clone());
    let bridge = IpcBridge::with_coordinator(journal, coordinator);
    let (mut client, server) = duplex(64 * 1024);
    let (mut server_reader, mut server_writer) = tokio::io::split(server);
    let command = |request_id: &str, prompt: &str| generated::CommandEnvelope {
        protocol: Some(protocol()),
        request_id: request_id.into(),
        client_id: "client".into(),
        core_instance_id: String::new(),
        session_epoch: 0,
        command: Some(generated::command_envelope::Command::StartTask(
            generated::StartTask {
                task_id: "task-conversation".into(),
                prompt: prompt.into(),
                workspace_path: ".".into(),
                preferred_route_hint: "cloud".into(),
                execution_kind: "dialogue".into(),
                conversation_id: "conversation-1".into(),
                client_message_id: "client-message-1".into(),
                goal_id: String::new(),
                ..Default::default()
            },
        )),
    };

    transport::write_frame(&mut client, &command("start-1", "same").encode_to_vec())
        .await
        .expect("first command writes");
    bridge
        .process_once(&mut server_reader, &mut server_writer)
        .await
        .expect("first command serves");
    assert!(matches!(
        events.recv().await,
        Ok(CoreEvent::TaskStarted { .. })
    ));

    transport::write_frame(&mut client, &command("start-retry", "same").encode_to_vec())
        .await
        .expect("retry writes");
    bridge
        .process_once(&mut server_reader, &mut server_writer)
        .await
        .expect("retry serves");

    transport::write_frame(
        &mut client,
        &command("start-conflict", "different").encode_to_vec(),
    )
    .await
    .expect("conflict writes");
    bridge
        .process_once(&mut server_reader, &mut server_writer)
        .await
        .expect("conflict serves");
    let frame = transport::read_frame(&mut client)
        .await
        .expect("typed rejection reads");
    let envelope = generated::EventEnvelope::decode(frame.as_slice()).expect("rejection decodes");
    let Some(generated::event_envelope::Event::ConversationEventLog(result)) = envelope.event
    else {
        panic!("conversation rejection missing");
    };
    assert_eq!(result.operation, "accept");
    assert_eq!(result.error_code, "idempotency_conflict");

    let mut duplicate_started = false;
    while let Ok(Ok(event)) =
        tokio::time::timeout(std::time::Duration::from_millis(50), events.recv()).await
    {
        duplicate_started |= matches!(event, CoreEvent::TaskStarted { .. });
    }
    assert!(
        !duplicate_started,
        "retry or conflict dispatched a second task"
    );
    let _ = std::fs::remove_file(path);
}

#[tokio::test]
async fn hive_conversation_rejects_clients_without_the_shell_role() {
    let path = std::env::temp_dir().join(format!(
        "evohime-ipc-hive-forbidden-{}-{}.db",
        std::process::id(),
        uuid::Uuid::now_v7()
    ));
    let journal = EventJournal::open(&path).expect("journal opens");
    let (coordinator, mut events) = TaskCoordinator::new_with_journal(16, None, journal.clone());
    let bridge = IpcBridge::with_coordinator(journal, coordinator);
    let (mut client, server) = duplex(64 * 1024);
    let (mut server_reader, mut server_writer) = tokio::io::split(server);
    let command = generated::CommandEnvelope {
        protocol: Some(protocol()),
        request_id: "hive-forbidden".into(),
        // A command frame may claim any client id; only the handshake identity
        // decides whether the Hive route is reachable.
        client_id: "electron-shell".into(),
        core_instance_id: String::new(),
        session_epoch: 0,
        command: Some(generated::command_envelope::Command::StartTask(
            generated::StartTask {
                task_id: "task-hive-forbidden".into(),
                prompt: "Исполняй".into(),
                workspace_path: ".".into(),
                preferred_route_hint: "hive".into(),
                execution_kind: "dialogue".into(),
                conversation_id: "hive-system-chat".into(),
                client_message_id: "client-message-hive-forbidden".into(),
                ..Default::default()
            },
        )),
    };
    transport::write_frame(&mut client, &command.encode_to_vec())
        .await
        .expect("forbidden command writes");
    bridge
        .process_once(&mut server_reader, &mut server_writer)
        .await
        .expect("forbidden command serves");
    let frame = transport::read_frame(&mut client)
        .await
        .expect("typed rejection reads");
    let envelope = generated::EventEnvelope::decode(frame.as_slice()).expect("rejection decodes");
    let Some(generated::event_envelope::Event::ConversationEventLog(result)) = envelope.event
    else {
        panic!("conversation rejection missing");
    };
    assert_eq!(result.operation, "accept");
    assert_eq!(result.error_code, "forbidden");
    assert_eq!(result.conversation_id, "hive-system-chat");

    let dispatched =
        tokio::time::timeout(std::time::Duration::from_millis(50), events.recv()).await;
    assert!(
        !matches!(dispatched, Ok(Ok(CoreEvent::TaskStarted { .. }))),
        "a client without the shell role dispatched a Hive task"
    );
    let _ = std::fs::remove_file(path);
}

#[tokio::test]
async fn hive_conversation_accepts_the_authenticated_shell_role() {
    let path = std::env::temp_dir().join(format!(
        "evohime-ipc-hive-shell-{}-{}.db",
        std::process::id(),
        uuid::Uuid::now_v7()
    ));
    // A plain directory keeps Hive worktree isolation out of this repository.
    let workspace = std::env::temp_dir().join(format!(
        "evohime-ipc-hive-workspace-{}",
        uuid::Uuid::now_v7()
    ));
    std::fs::create_dir_all(&workspace).expect("hive workspace creates");
    let journal = EventJournal::open(&path).expect("journal opens");
    let (coordinator, mut events) = TaskCoordinator::new_with_journal(16, None, journal.clone());
    let bridge = IpcBridge::with_coordinator(journal, coordinator);
    let (mut client, server) = duplex(64 * 1024);
    let (mut server_reader, mut server_writer) = tokio::io::split(server);
    let command = generated::CommandEnvelope {
        protocol: Some(protocol()),
        request_id: "hive-shell".into(),
        client_id: "electron-shell".into(),
        core_instance_id: String::new(),
        session_epoch: 0,
        command: Some(generated::command_envelope::Command::StartTask(
            generated::StartTask {
                task_id: "task-hive-shell".into(),
                prompt: "Исполняй".into(),
                workspace_path: workspace.to_string_lossy().into_owned(),
                execution_kind: "dialogue".into(),
                conversation_id: "hive-system-chat".into(),
                client_message_id: "client-message-hive-shell".into(),
                ..Default::default()
            },
        )),
    };
    transport::write_frame(&mut client, &command.encode_to_vec())
        .await
        .expect("shell command writes");
    let shell = AuthenticatedIpcClient {
        connection_generation: "test-connection".into(),
        owner_shell_verified: false,
        client_id: "electron-shell".into(),
        client_role: "shell".into(),
        client_capabilities: Vec::new(),
    };
    bridge
        .process_once_as(Some(&shell), None, &mut server_reader, &mut server_writer)
        .await
        .expect("shell command serves");

    let started = tokio::time::timeout(std::time::Duration::from_secs(5), events.recv()).await;
    assert!(matches!(started, Ok(Ok(CoreEvent::TaskStarted { .. }))));
    let _ = std::fs::remove_file(path);
}

#[tokio::test]
async fn ordinary_chat_reference_binding_requires_shell_and_pins_exact_set() {
    use crate::workspace_sets as sets;
    let directory = tempfile::tempdir().expect("tempdir");
    let primary = directory.path().join("primary");
    let reference = directory.path().join("reference");
    std::fs::create_dir(&primary).expect("primary");
    std::fs::create_dir(&reference).expect("reference");
    let root = |id: &str, path: &std::path::Path, kind| sets::WorkspaceRootBinding {
        root_id: id.into(),
        alias: id.into(),
        canonical_path: path.to_string_lossy().into_owned(),
        kind,
        vcs: None,
        grants: vec![sets::RootGrant {
            capability: "read".into(),
            mode: sets::GrantMode::ReadOnly,
        }],
        execution_policy_ref: None,
        sensitivity_policy_ref: None,
        enabled: true,
    };
    let set = sets::canonicalize_and_hash(
        sets::WorkspaceSet {
            schema_version: sets::SCHEMA_VERSION,
            id: "project-reference-set".into(),
            version: 1,
            name: "Project".into(),
            default_root_id: Some("primary".into()),
            roots: vec![
                root("primary", &primary, sets::RootKind::PlainFolder),
                root(
                    "reference",
                    &reference,
                    sets::RootKind::ReadOnlyReferenceRoot,
                ),
            ],
            shared_instruction_policy: None,
            created_at_ms: 1,
            updated_at_ms: 1,
            content_hash: String::new(),
        },
        &sets::default_policy(),
    )
    .expect("validated set");
    let journal = EventJournal::open(directory.path().join("journal.db")).expect("journal");
    {
        let database = journal.database().lock().await;
        assert!(evohime_local_storage::workspace_sets_store::create(
            database.connection(),
            &set.id,
            &serde_json::to_vec(&set).unwrap(),
            &set.content_hash,
            1
        )
        .unwrap());
    }
    let (coordinator, _events) = TaskCoordinator::new_with_journal(16, None, journal.clone());
    let bridge = IpcBridge::with_coordinator(journal.clone(), coordinator);
    let command =
        |request_id: &str, task_id: &str, workspace: &std::path::Path| generated::CommandEnvelope {
            protocol: Some(protocol()),
            request_id: request_id.into(),
            client_id: "electron-shell".into(),
            core_instance_id: String::new(),
            session_epoch: 0,
            command: Some(generated::command_envelope::Command::StartTask(
                generated::StartTask {
                    task_id: task_id.into(),
                    prompt: "Read a reference".into(),
                    workspace_path: workspace.to_string_lossy().into_owned(),
                    preferred_route_hint: "cloud".into(),
                    execution_kind: "dialogue".into(),
                    conversation_id: "reference-chat".into(),
                    client_message_id: task_id.into(),
                    workspace_selection: Some(generated::TaskWorkspaceSelection {
                        set_id: set.id.clone(),
                        version: set.version,
                        content_hash: set.content_hash.clone(),
                        reference_root_ids: vec!["reference".into()],
                    }),
                    ..Default::default()
                },
            )),
        };
    let (mut client, server) = duplex(64 * 1024);
    let (mut reader, mut writer) = tokio::io::split(server);
    transport::write_frame(
        &mut client,
        &command("unauth", "unauth-task", &primary).encode_to_vec(),
    )
    .await
    .unwrap();
    bridge.process_once(&mut reader, &mut writer).await.unwrap();
    let frame = transport::read_frame(&mut client).await.unwrap();
    let envelope = generated::EventEnvelope::decode(frame.as_slice()).unwrap();
    let Some(generated::event_envelope::Event::ConversationEventLog(rejection)) = envelope.event
    else {
        panic!("typed rejection missing");
    };
    assert_eq!(rejection.error_code, "forbidden");

    let shell = AuthenticatedIpcClient {
        connection_generation: "test-connection".into(),
        owner_shell_verified: false,
        client_id: "electron-shell".into(),
        client_role: "shell".into(),
        client_capabilities: Vec::new(),
    };
    transport::write_frame(
        &mut client,
        &command("wrong", "wrong-task", &reference).encode_to_vec(),
    )
    .await
    .unwrap();
    bridge
        .process_once_as(Some(&shell), None, &mut reader, &mut writer)
        .await
        .unwrap();
    let frame = transport::read_frame(&mut client).await.unwrap();
    let envelope = generated::EventEnvelope::decode(frame.as_slice()).unwrap();
    let Some(generated::event_envelope::Event::ConversationEventLog(rejection)) = envelope.event
    else {
        panic!("typed rejection missing");
    };
    assert_eq!(rejection.error_code, "invalid_workspace_binding");

    transport::write_frame(
        &mut client,
        &command("valid", "valid-task", &primary).encode_to_vec(),
    )
    .await
    .unwrap();
    bridge
        .process_once_as(Some(&shell), None, &mut reader, &mut writer)
        .await
        .unwrap();
    let database = journal.database().lock().await;
    assert!(
        evohime_local_storage::workspace_sets_store::get_run_binding(
            database.connection(),
            "unauth-task"
        )
        .unwrap()
        .is_none()
    );
    assert!(
        evohime_local_storage::workspace_sets_store::get_run_binding(
            database.connection(),
            "wrong-task"
        )
        .unwrap()
        .is_none()
    );
    let raw = evohime_local_storage::workspace_sets_store::get_run_binding(
        database.connection(),
        "valid-task",
    )
    .unwrap()
    .expect("receipt");
    let receipt: sets::PinnedChatWorkspace = serde_json::from_slice(&raw).expect("typed receipt");
    receipt
        .validate(
            &set,
            &sets::TrustedChatTask {
                task_id: "valid-task",
                conversation_id: "reference-chat",
                workspace_root: &primary,
            },
        )
        .expect("actual task receipt");
}

#[tokio::test]
async fn hive_system_chat_accepts_tasks_across_different_workspaces() {
    let path = std::env::temp_dir().join(format!(
        "evohime-ipc-hive-multi-ws-{}.db",
        uuid::Uuid::now_v7()
    ));
    let workspace_a =
        std::env::temp_dir().join(format!("evohime-ipc-hive-ws-a-{}", uuid::Uuid::now_v7()));
    let workspace_b =
        std::env::temp_dir().join(format!("evohime-ipc-hive-ws-b-{}", uuid::Uuid::now_v7()));
    std::fs::create_dir_all(&workspace_a).expect("workspace a creates");
    std::fs::create_dir_all(&workspace_b).expect("workspace b creates");
    let journal = EventJournal::open(&path).expect("journal opens");
    // Симулируем существующую БД, где hive-system-chat был создан с пустым workspace_path.
    journal
        .accept_conversation_message(
            "hive-system-chat",
            &crate::task_memory::project_scope_id(""),
            "task-hive-legacy",
            "task-hive-legacy",
            "Первичная запись",
        )
        .await
        .expect("legacy hive-system-chat entry accepts");
    let (coordinator, mut events) = TaskCoordinator::new_with_journal(16, None, journal.clone());
    let bridge = IpcBridge::with_coordinator(journal, coordinator);
    let (mut client, server) = duplex(64 * 1024);
    let (mut server_reader, mut server_writer) = tokio::io::split(server);
    let shell = AuthenticatedIpcClient {
        connection_generation: "test-connection".into(),
        owner_shell_verified: false,
        client_id: "hive-daemon".into(),
        client_role: "shell".into(),
        client_capabilities: Vec::new(),
    };

    let cases = [
        ("task-hive-ws-a", workspace_a.to_string_lossy().into_owned()),
        ("task-hive-ws-b", workspace_b.to_string_lossy().into_owned()),
    ];
    for (task_id, workspace_path) in cases {
        let command = generated::CommandEnvelope {
            protocol: Some(protocol()),
            request_id: format!("req-{task_id}"),
            client_id: "hive-daemon".into(),
            core_instance_id: String::new(),
            session_epoch: 0,
            command: Some(generated::command_envelope::Command::StartTask(
                generated::StartTask {
                    task_id: task_id.into(),
                    prompt: format!("Задача {task_id}"),
                    workspace_path,
                    execution_kind: "agent".into(),
                    conversation_id: "hive-system-chat".into(),
                    client_message_id: task_id.into(),
                    ..Default::default()
                },
            )),
        };
        transport::write_frame(&mut client, &command.encode_to_vec())
            .await
            .expect("hive command writes");
        bridge
            .process_once_as(Some(&shell), None, &mut server_reader, &mut server_writer)
            .await
            .expect("hive command serves");
        let started = tokio::time::timeout(std::time::Duration::from_secs(5), async {
            loop {
                match events.recv().await {
                    Ok(CoreEvent::TaskStarted {
                        task_id: started_id,
                        ..
                    }) if started_id == task_id => {
                        break true;
                    }
                    Ok(_) => continue,
                    Err(_) => break false,
                }
            }
        })
        .await;
        assert_eq!(started, Ok(true), "expected TaskStarted for {task_id}");
    }

    let _ = std::fs::remove_file(path);
    let _ = std::fs::remove_dir_all(workspace_a);
    let _ = std::fs::remove_dir_all(workspace_b);
}

#[tokio::test]
async fn handshake_exposes_runtime_identity() {
    let path =
        std::env::temp_dir().join(format!("evohime-ipc-handshake-{}.db", std::process::id()));
    let _ = std::fs::remove_file(&path);
    let journal = EventJournal::open(&path).expect("journal opens");
    let expected_core_instance_id = journal.owner_effect_core_instance_id.clone();
    let bridge = IpcBridge::new(journal);
    let (mut client, server) = duplex(16 * 1024);
    let (mut server_reader, mut server_writer) = tokio::io::split(server);
    let command = generated::CommandEnvelope {
        protocol: Some(protocol()),
        request_id: "handshake".into(),
        client_id: "client".into(),
        core_instance_id: String::new(),
        session_epoch: 9,
        command: Some(generated::command_envelope::Command::Handshake(
            generated::Handshake {
                protocol: Some(protocol()),
                client_id: "client".into(),
                session_id: "session".into(),
                session_epoch: 9,
                last_event_sequence: 0,
                capabilities: vec!["task.crud".into()],
                client_role: "shell".into(),
                nonce: String::new(),
                proof: String::new(),
            },
        )),
    };
    transport::write_frame(&mut client, &command.encode_to_vec())
        .await
        .expect("handshake writes");
    bridge
        .process_once(&mut server_reader, &mut server_writer)
        .await
        .expect("handshake serves");
    let response = transport::read_frame(&mut client)
        .await
        .expect("response reads");
    let event = generated::EventEnvelope::decode(response.as_slice()).expect("event decodes");
    assert!(!event.core_instance_id.is_empty());
    assert_eq!(event.core_instance_id, expected_core_instance_id);
    assert!(event.session_epoch > 0);
    let _ = std::fs::remove_file(path);
}

#[tokio::test]
async fn malformed_command_is_rejected_without_crashing_bridge() {
    let path =
        std::env::temp_dir().join(format!("evohime-ipc-malformed-{}.db", std::process::id()));
    let _ = std::fs::remove_file(&path);
    let bridge = IpcBridge::new(EventJournal::open(&path).expect("journal opens"));
    let (mut client, server) = duplex(1024);
    let (mut server_reader, mut server_writer) = tokio::io::split(server);
    transport::write_frame(&mut client, &[0xff, 0x00, 0x01])
        .await
        .expect("malformed frame writes");
    assert!(matches!(
        bridge
            .process_once(&mut server_reader, &mut server_writer)
            .await,
        Err(IpcBridgeError::Protobuf(_))
    ));
    let _ = std::fs::remove_file(path);
}

#[tokio::test]
async fn reconnect_replays_only_events_after_last_sequence() {
    let path =
        std::env::temp_dir().join(format!("evohime-ipc-reconnect-{}.db", std::process::id()));
    let _ = std::fs::remove_file(&path);
    let journal = EventJournal::open(&path).expect("journal opens");
    let first = journal
        .record(&CoreEvent::TaskStarted {
            task_id: "task-reconnect".into(),
            prompt: evohime_model_provenance::OMITTED_MESSAGE_MARKER.into(),
        })
        .await
        .expect("first event");
    journal
        .record(&CoreEvent::TaskCompleted {
            task_id: "task-reconnect".into(),
            final_message: "two".into(),
            terminal_status: None,
        })
        .await
        .expect("second event");
    let bridge = IpcBridge::new(journal);
    let (mut client, server) = duplex(16 * 1024);
    let (mut server_reader, mut server_writer) = tokio::io::split(server);
    let command = generated::CommandEnvelope {
        protocol: Some(protocol()),
        request_id: "reconnect".into(),
        client_id: "client".into(),
        core_instance_id: String::new(),
        session_epoch: 0,
        command: Some(generated::command_envelope::Command::ReplayEvents(
            generated::ReplayEvents {
                after_sequence: first as u64,
            },
        )),
    };
    transport::write_frame(&mut client, &command.encode_to_vec())
        .await
        .expect("reconnect writes");
    bridge
        .process_once(&mut server_reader, &mut server_writer)
        .await
        .expect("reconnect serves");
    let response = transport::read_frame(&mut client)
        .await
        .expect("event reads");
    let event = generated::EventEnvelope::decode(response.as_slice()).expect("event decodes");
    assert_eq!(event.event_type, "task.completed");
    assert_eq!(event.sequence_id, first as u64 + 1);
    let _ = std::fs::remove_file(path);
}

#[tokio::test]
async fn serves_task_crud_and_replays_deduplicated_create() {
    let path = std::env::temp_dir().join(format!("evohime-ipc-task-{}.db", std::process::id()));
    let _ = std::fs::remove_file(&path);
    let journal = EventJournal::open(&path).expect("journal opens");
    let (coordinator, _events) = TaskCoordinator::new_with_journal(8, None, journal.clone());
    let bridge = IpcBridge::with_coordinator(journal, coordinator);
    register_mock_research_service(&bridge, None);
    let (mut client, server) = duplex(16 * 1024);
    let (mut server_reader, mut server_writer) = tokio::io::split(server);
    let command = generated::CommandEnvelope {
        protocol: Some(protocol()),
        request_id: "create-project-1".into(),
        client_id: "test-client".into(),
        core_instance_id: String::new(),
        session_epoch: 1,
        command: Some(generated::command_envelope::Command::CreateProject(
            generated::CreateProject {
                project_id: "project-1".into(),
                title: "Demo".into(),
                workspace_path: "C:\\Projects\\demo".into(),
                source_ref: "plan:0a".into(),
            },
        )),
    };
    transport::write_frame(&mut client, &command.encode_to_vec())
        .await
        .expect("command writes");
    bridge
        .process_once(&mut server_reader, &mut server_writer)
        .await
        .expect("project creates");
    let first = transport::read_frame(&mut client)
        .await
        .expect("first response");

    transport::write_frame(&mut client, &command.encode_to_vec())
        .await
        .expect("duplicate writes");
    bridge
        .process_once(&mut server_reader, &mut server_writer)
        .await
        .expect("duplicate replays");
    let second = transport::read_frame(&mut client)
        .await
        .expect("second response");
    assert_eq!(first, second);

    let mut conflict = command.clone();
    if let Some(generated::command_envelope::Command::CreateProject(project)) =
        &mut conflict.command
    {
        project.title = "Different".into();
    }
    transport::write_frame(&mut client, &conflict.encode_to_vec())
        .await
        .expect("conflicting writes");
    assert!(bridge
        .process_once(&mut server_reader, &mut server_writer)
        .await
        .is_err());
    let _ = std::fs::remove_file(path);
}

#[tokio::test]
async fn imports_prd_without_touching_workspace_and_rejects_duplicate_import() {
    let path = std::env::temp_dir().join(format!("evohime-ipc-prd-{}.db", std::process::id()));
    let _ = std::fs::remove_file(&path);
    let journal = EventJournal::open(&path).expect("journal opens");
    let (coordinator, _events) = TaskCoordinator::new_with_journal(8, None, journal.clone());
    let bridge = IpcBridge::with_coordinator(journal.clone(), coordinator);
    let (mut client, server) = duplex(32 * 1024);
    let (mut server_reader, mut server_writer) = tokio::io::split(server);
    let project = generated::CommandEnvelope {
        protocol: Some(protocol()),
        request_id: "project-prd".into(),
        client_id: "prd-client".into(),
        core_instance_id: String::new(),
        session_epoch: 1,
        command: Some(generated::command_envelope::Command::CreateProject(
            generated::CreateProject {
                project_id: "project-prd".into(),
                title: "PRD".into(),
                workspace_path: "C:\\Projects\\prd".into(),
                source_ref: String::new(),
            },
        )),
    };
    transport::write_frame(&mut client, &project.encode_to_vec())
        .await
        .expect("project writes");
    bridge
        .process_once(&mut server_reader, &mut server_writer)
        .await
        .expect("project creates");
    let _ = transport::read_frame(&mut client)
        .await
        .expect("project response");

    let import = generated::CommandEnvelope {
        protocol: Some(protocol()),
        request_id: "import-prd-1".into(),
        client_id: "prd-client".into(),
        core_instance_id: String::new(),
        session_epoch: 1,
        command: Some(generated::command_envelope::Command::ImportPrd(
            generated::ImportPrd {
                import_id: "import-1".into(),
                project_id: "project-prd".into(),
                origin: "prd.md".into(),
                version: "v1".into(),
                source_text: "# Plan\n\n## Task\n- [ ] Pass\n".into(),
            },
        )),
    };
    transport::write_frame(&mut client, &import.encode_to_vec())
        .await
        .expect("import writes");
    bridge
        .process_once(&mut server_reader, &mut server_writer)
        .await
        .expect("import succeeds");
    let response = transport::read_frame(&mut client)
        .await
        .expect("import response");
    let event = generated::EventEnvelope::decode(response.as_slice()).expect("event decodes");
    assert_eq!(event.event_type, "prd.imported");
    assert_eq!(
        journal
            .list_task_graph("project-prd")
            .await
            .unwrap()
            .0
            .len(),
        1
    );

    let mut duplicate = import;
    if let Some(generated::command_envelope::Command::ImportPrd(request)) = &mut duplicate.command {
        request.source_text.push_str("\n## Another");
        duplicate.request_id = "import-prd-2".into();
    }
    transport::write_frame(&mut client, &duplicate.encode_to_vec())
        .await
        .expect("duplicate writes");
    assert!(bridge
        .process_once(&mut server_reader, &mut server_writer)
        .await
        .is_err());
    assert_eq!(
        journal
            .list_task_graph("project-prd")
            .await
            .unwrap()
            .0
            .len(),
        1
    );
    let _ = std::fs::remove_file(path);
}

#[tokio::test]
async fn serves_run_doctor_with_real_storage_and_pipe_state() {
    let path = std::env::temp_dir().join(format!("evohime-ipc-doctor-{}.db", std::process::id()));
    let _ = std::fs::remove_file(&path);
    let journal = EventJournal::open(&path).expect("journal opens");
    let (coordinator, _events) = TaskCoordinator::new_with_journal(8, None, journal.clone());
    let bridge = IpcBridge::with_coordinator(journal, coordinator);
    register_mock_research_service(&bridge, None);
    let (mut client, server) = duplex(16 * 1024);
    let (mut server_reader, mut server_writer) = tokio::io::split(server);
    let command = generated::CommandEnvelope {
        protocol: Some(protocol()),
        request_id: "doctor-1".into(),
        client_id: "doctor-client".into(),
        core_instance_id: String::new(),
        session_epoch: 1,
        command: Some(generated::command_envelope::Command::RunDoctor(
            generated::RunDoctor {
                project_id: String::new(),
                detail_level: 1,
            },
        )),
    };
    transport::write_frame(&mut client, &command.encode_to_vec())
        .await
        .expect("command writes");
    bridge
        .process_once(&mut server_reader, &mut server_writer)
        .await
        .expect("doctor serves");
    let response = transport::read_frame(&mut client)
        .await
        .expect("response reads");
    let event = generated::EventEnvelope::decode(response.as_slice()).expect("event decodes");
    assert_eq!(event.event_type, "doctor.report");
    let report: serde_json::Value =
        serde_json::from_slice(&event.payload).expect("doctor report is valid json");
    assert_eq!(report["bounded"], serde_json::json!(true));
    let checks = report["checks"].as_array().expect("checks array");
    assert_eq!(checks.len(), 8);
    let storage_check = checks
        .iter()
        .find(|check| check["id"] == "storage")
        .expect("storage check present");
    // A freshly-opened journal exists, is writable, and is on the
    // current schema version, so this reflects real (not fabricated)
    // storage state.
    assert_eq!(storage_check["status"], serde_json::json!("OK"));
    let permissions_check = checks
        .iter()
        .find(|check| check["id"] == "permissions")
        .expect("permissions check present");
    // No project_id was supplied, so the permissions probe is honestly
    // fail-closed rather than fabricated as healthy.
    assert_ne!(permissions_check["status"], serde_json::json!("OK"));
    let _ = std::fs::remove_file(path);
}

#[tokio::test]
async fn saves_and_lists_research_evidence_against_real_storage() {
    let path = std::env::temp_dir().join(format!("evohime-ipc-research-{}.db", std::process::id()));
    let _ = std::fs::remove_file(&path);
    let journal = EventJournal::open(&path).expect("journal opens");
    let (coordinator, _events) = TaskCoordinator::new_with_journal(8, None, journal.clone());
    let bridge = IpcBridge::with_coordinator(journal, coordinator);
    register_mock_research_service(&bridge, None);
    let (mut client, server) = duplex(16 * 1024);
    let (mut server_reader, mut server_writer) = tokio::io::split(server);

    let save = generated::CommandEnvelope {
        protocol: Some(protocol()),
        request_id: "research-save-1".into(),
        client_id: "research-client".into(),
        core_instance_id: String::new(),
        session_epoch: 1,
        command: Some(generated::command_envelope::Command::SaveResearchEvidence(
            generated::SaveResearchEvidence {
                work_item_id: "task-42".into(),
                source_kind: "url".into(),
                source_ref: "https://example.test/article".into(),
                title: "Example Article".into(),
                publisher: "Example Org".into(),
                content_type: "text/html".into(),
                raw_excerpt: "Useful finding sk-secret alice@example.test".into(),
                retrieved_at_ms: 1_700_000_000_000,
                ttl_ms: 3_600_000,
            },
        )),
    };
    transport::write_frame(&mut client, &save.encode_to_vec())
        .await
        .expect("save writes");
    bridge
        .process_once(&mut server_reader, &mut server_writer)
        .await
        .expect("save serves");
    let response = transport::read_frame(&mut client)
        .await
        .expect("save response reads");
    let event = generated::EventEnvelope::decode(response.as_slice()).expect("event decodes");
    assert_eq!(event.event_type, "research.evidence.saved");
    let saved: serde_json::Value =
        serde_json::from_slice(&event.payload).expect("save payload is valid json");
    assert_eq!(saved["work_item_id"], serde_json::json!("task-42"));
    let evidence_id = saved["id"].as_str().expect("id present").to_owned();
    assert_eq!(
        saved["evidence"]["excerpt"],
        serde_json::json!("Useful finding [REDACTED] [REDACTED]")
    );

    let list = generated::CommandEnvelope {
        protocol: Some(protocol()),
        request_id: "research-list-1".into(),
        client_id: "research-client".into(),
        core_instance_id: String::new(),
        session_epoch: 1,
        command: Some(generated::command_envelope::Command::ListResearchEvidence(
            generated::ListResearchEvidence {
                work_item_id: "task-42".into(),
            },
        )),
    };
    transport::write_frame(&mut client, &list.encode_to_vec())
        .await
        .expect("list writes");
    bridge
        .process_once(&mut server_reader, &mut server_writer)
        .await
        .expect("list serves");
    let response = transport::read_frame(&mut client)
        .await
        .expect("list response reads");
    let event = generated::EventEnvelope::decode(response.as_slice()).expect("event decodes");
    assert_eq!(event.event_type, "research.evidence.list");
    let listed: serde_json::Value =
        serde_json::from_slice(&event.payload).expect("list payload is valid json");
    let records = listed["records"].as_array().expect("records array");
    assert_eq!(records.len(), 1);
    assert_eq!(records[0]["id"], serde_json::json!(evidence_id));
    assert_eq!(records[0]["source_kind"], serde_json::json!("url"));
    assert_eq!(
        records[0]["redacted_excerpt"],
        serde_json::json!("Useful finding [REDACTED] [REDACTED]")
    );
    assert_eq!(records[0]["provenance_link"], serde_json::json!("task-42"));

    let _ = std::fs::remove_file(path);
}

fn run_research_fetch_command(
    work_item_id: &str,
    url: String,
    allowed_domains: Vec<String>,
    max_bytes: u64,
) -> generated::CommandEnvelope {
    generated::CommandEnvelope {
        protocol: Some(protocol()),
        request_id: format!("research-fetch-{work_item_id}"),
        client_id: "research-fetch-client".into(),
        core_instance_id: String::new(),
        session_epoch: 1,
        command: Some(generated::command_envelope::Command::RunResearchFetch(
            generated::RunResearchFetch {
                work_item_id: work_item_id.into(),
                url,
                title: "Example Article".into(),
                allowed_domains,
                max_bytes,
                max_latency_ms: 5_000,
                max_cost_micros: 0,
                ttl_ms: 3_600_000,
            },
        )),
    }
}

struct MockResearchTransport {
    fail_with: Option<String>,
}

impl crate::module_registry::ServiceTransport for MockResearchTransport {
    fn send(
        &self,
        request: evohime_service_contract::ServiceRequest,
    ) -> crate::module_registry::ServiceFuture<
        '_,
        Result<
            evohime_service_contract::ServiceResponse,
            evohime_service_contract::ServiceContractError,
        >,
    > {
        let fail_with = self.fail_with.clone();
        Box::pin(async move {
            match request {
                evohime_service_contract::ServiceRequest::Invoke {
                    request_id,
                    capability,
                    payload,
                    ..
                } => {
                    if let Some(msg) = fail_with {
                        return Err(
                            evohime_service_contract::ServiceContractError::invalid_input(msg),
                        );
                    }
                    if capability == "research.capture_evidence" {
                        let url = payload["url"]
                            .as_str()
                            .unwrap_or("https://example.test/article");
                        let title = payload["title"].as_str().unwrap_or("Example Article");
                        let publisher = payload["publisher"].as_str().unwrap_or("Example Org");
                        let content_type = payload["content_type"].as_str().unwrap_or("text/html");
                        let retrieved_at_ms = payload["retrieved_at_ms"].as_u64().unwrap_or(1);
                        let captured_at_ms = payload["captured_at_ms"].as_u64().unwrap_or(2);
                        let ttl_ms = payload["ttl_ms"].as_u64().unwrap_or(3_600_000);
                        let raw = payload["raw_excerpt"].as_str().unwrap_or_default();
                        let redacted = raw
                            .replace("sk-secret", "[REDACTED]")
                            .replace("alice@example.test", "[REDACTED]");
                        let excerpt_sha256 = crate::sha256_hex(redacted.as_bytes());
                        return Ok(evohime_service_contract::ServiceResponse::InvokeResult {
                            request_id,
                            payload: serde_json::json!({
                                "evidence": {
                                    "source": {
                                        "url": url,
                                        "title": title,
                                        "publisher": publisher,
                                        "content_type": content_type,
                                        "retrieved_at_ms": retrieved_at_ms,
                                    },
                                    "excerpt": redacted,
                                    "excerpt_sha256": excerpt_sha256,
                                    "captured_at_ms": captured_at_ms,
                                    "ttl_ms": ttl_ms,
                                }
                            }),
                        });
                    }
                    assert_eq!(capability, "research.fetch_url");
                    let url = payload["url"]
                        .as_str()
                        .unwrap_or("https://example.invalid/article");
                    let title = payload["title"].as_str().unwrap_or("Example Article");
                    let ttl_ms = payload["ttl_ms"].as_u64().unwrap_or(3_600_000);
                    let excerpt = "Useful finding [REDACTED] [REDACTED]";
                    let source_hash = crate::sha256_hex(excerpt.as_bytes());
                    let evidence = serde_json::json!({
                        "source": {
                            "url": url,
                            "title": title,
                            "publisher": "example.invalid",
                            "content_type": "text/plain",
                            "retrieved_at_ms": 1_700_000_000_000u64,
                        },
                        "excerpt": excerpt,
                        "excerpt_sha256": source_hash,
                        "captured_at_ms": 1_700_000_000_100u64,
                        "ttl_ms": ttl_ms,
                    });
                    Ok(evohime_service_contract::ServiceResponse::InvokeResult {
                        request_id,
                        payload: serde_json::json!({
                            "state": "completed",
                            "evidence": evidence,
                            "citation": {
                                "url": url,
                                "title": title,
                                "source_hash": source_hash,
                            },
                            "source_revision": serde_json::Value::Null,
                            "evidence_item": serde_json::Value::Null,
                        }),
                    })
                }
                _ => Ok(evohime_service_contract::ServiceResponse::Pong {
                    contract_version: evohime_service_contract::SERVICE_CONTRACT_VERSION,
                }),
            }
        })
    }
}

fn register_mock_research_service(bridge: &IpcBridge, fail_with: Option<String>) {
    let descriptor = evohime_service_contract::ServiceDescriptor {
        service_id: "research".to_owned(),
        version: "0.0.2".to_owned(),
        contract_version: evohime_service_contract::SERVICE_CONTRACT_VERSION,
        capabilities: vec![
            evohime_service_contract::ServiceCapabilityDescriptor {
                name: "research.fetch_url".to_owned(),
                description: "Mock fetch_url".to_owned(),
                input_schema: serde_json::json!({"type": "object"}),
                required_permissions: vec!["network.fetch".to_owned()],
                supports_streaming: false,
            },
            evohime_service_contract::ServiceCapabilityDescriptor {
                name: "research.capture_evidence".to_owned(),
                description: "Mock capture_evidence".to_owned(),
                input_schema: serde_json::json!({"type": "object"}),
                required_permissions: vec!["network.fetch".to_owned()],
                supports_streaming: false,
            },
        ],
    };
    bridge
        .module_registry()
        .register(
            descriptor,
            std::sync::Arc::new(MockResearchTransport { fail_with }),
        )
        .expect("register mock research service");
}

#[tokio::test]
async fn run_research_fetch_persists_real_evidence_from_a_live_http_get() {
    let path = std::env::temp_dir().join(format!(
        "evohime-ipc-research-fetch-ok-{}.db",
        std::process::id()
    ));
    let _ = std::fs::remove_file(&path);
    let journal = EventJournal::open(&path).expect("journal opens");
    let (coordinator, _events) = TaskCoordinator::new_with_journal(8, None, journal.clone());
    let bridge = IpcBridge::with_coordinator(journal.clone(), coordinator);
    register_mock_research_service(&bridge, None);
    let (mut client, server_io) = duplex(16 * 1024);
    let (mut server_reader, mut server_writer) = tokio::io::split(server_io);

    let command = run_research_fetch_command(
        "task-fetch-ok",
        "https://example.invalid/article".into(),
        vec!["example.invalid".into()],
        4096,
    );
    transport::write_frame(&mut client, &command.encode_to_vec())
        .await
        .expect("fetch command writes");
    bridge
        .process_once(&mut server_reader, &mut server_writer)
        .await
        .expect("fetch serves");
    let response = transport::read_frame(&mut client)
        .await
        .expect("fetch response reads");
    let event = generated::EventEnvelope::decode(response.as_slice()).expect("event decodes");
    assert_eq!(event.event_type, "research.fetch.completed");
    let payload: serde_json::Value =
        serde_json::from_slice(&event.payload).expect("fetch payload is valid json");
    assert_eq!(payload["state"], serde_json::json!("completed"));
    assert_eq!(
        payload["evidence"]["excerpt"],
        serde_json::json!("Useful finding [REDACTED] [REDACTED]")
    );
    let evidence_id = payload["id"].as_str().expect("id present").to_owned();

    let records = journal
        .list_research_evidence("task-fetch-ok")
        .await
        .expect("evidence lists from real storage");
    assert_eq!(records.len(), 1);
    assert_eq!(records[0].id, evidence_id);
    assert_eq!(
        records[0].redacted_excerpt,
        "Useful finding [REDACTED] [REDACTED]"
    );

    let _ = std::fs::remove_file(path);
}

#[tokio::test]
async fn run_research_fetch_fails_when_service_errors_and_persists_nothing() {
    let path = std::env::temp_dir().join(format!(
        "evohime-ipc-research-fetch-denied-{}.db",
        std::process::id()
    ));
    let _ = std::fs::remove_file(&path);
    let journal = EventJournal::open(&path).expect("journal opens");
    let (coordinator, _events) = TaskCoordinator::new_with_journal(8, None, journal.clone());
    let bridge = IpcBridge::with_coordinator(journal.clone(), coordinator);
    register_mock_research_service(&bridge, Some("domain is not in the allowlist".into()));
    let (mut client, server_io) = duplex(16 * 1024);
    let (mut server_reader, mut server_writer) = tokio::io::split(server_io);

    let command = run_research_fetch_command(
        "task-fetch-denied",
        "https://blocked.invalid/article".into(),
        vec!["not-the-mock-domain.example".into()],
        4096,
    );
    transport::write_frame(&mut client, &command.encode_to_vec())
        .await
        .expect("fetch command writes");
    let outcome = bridge
        .process_once(&mut server_reader, &mut server_writer)
        .await;
    assert!(
        outcome.is_err(),
        "failed service fetch must fail the command"
    );

    let records = journal
        .list_research_evidence("task-fetch-denied")
        .await
        .expect("list succeeds");
    assert!(records.is_empty(), "no evidence should be persisted");

    let _ = std::fs::remove_file(path);
}

#[tokio::test]
async fn run_research_fetch_fails_when_research_service_unavailable() {
    let path = std::env::temp_dir().join(format!(
        "evohime-ipc-research-fetch-unavail-{}.db",
        std::process::id()
    ));
    let _ = std::fs::remove_file(&path);
    let journal = EventJournal::open(&path).expect("journal opens");
    let (coordinator, _events) = TaskCoordinator::new_with_journal(8, None, journal.clone());
    let bridge = IpcBridge::with_coordinator(journal.clone(), coordinator);
    let (mut client, server_io) = duplex(16 * 1024);
    let (mut server_reader, mut server_writer) = tokio::io::split(server_io);

    let command = run_research_fetch_command(
        "task-fetch-unavail",
        "https://example.invalid/article".into(),
        vec!["example.invalid".into()],
        4096,
    );
    transport::write_frame(&mut client, &command.encode_to_vec())
        .await
        .expect("fetch command writes");
    let outcome = bridge
        .process_once(&mut server_reader, &mut server_writer)
        .await;
    assert!(outcome.is_err(), "missing research service must fail");

    let records = journal
        .list_research_evidence("task-fetch-unavail")
        .await
        .expect("list succeeds");
    assert!(records.is_empty(), "no evidence should be persisted");

    let _ = std::fs::remove_file(path);
}

#[tokio::test]
async fn receipt_trace_partitions_interleaved_attempts_and_rejects_missing_receipts() {
    use crate::receipt_trace::{freeze_terminal_attempt, terminal_contract};
    use evohime_receipts::runtime::{ActionRequest, PolicyDecision, ReceiptRuntime};
    use evohime_service_contract::execution_trace_evaluation::{
        TraceAssertionRule, TraceEvaluationError, TraceEvaluationOutcome,
    };

    let root = tempfile::tempdir().unwrap();
    let keys = ReceiptKeyManager::new(root.path());
    keys.initialize().unwrap();
    let signer = crate::CoreReceiptSigner(Arc::new(keys));
    let journal = EventJournal::open(root.path().join("events.db")).unwrap();
    let mut database = journal.database().lock().await;
    let run_id = uuid::Uuid::new_v4().to_string();
    let requests = ["one", "two"].map(|arg| ActionRequest {
        action_id: uuid::Uuid::now_v7(),
        task_id: run_id.clone(),
        run_id: run_id.clone(),
        tool_name: "bash".into(),
        policy_id: "permission:ShellExecute".into(),
        normalized_scope: "workspace".into(),
        input: serde_json::json!({"program":"echo","args":[arg]}),
        policy_decision: PolicyDecision::Allow,
        approval_id: None,
        parent_approval_ref: None,
        preview: "echo".into(),
    });
    for request in &requests {
        let mut runtime = ReceiptRuntime::new(database.connection_mut(), &signer).unwrap();
        runtime.prepare(request.clone()).unwrap();
        runtime.mark_started(request.action_id).unwrap();
        record_ledger_tool_call(&database, request, None, None);
    }
    for request in requests.iter().rev() {
        let id = request.action_id.to_string();
        let digest = evohime_receipts::sha256_hex(b"observed");
        let mut runtime = ReceiptRuntime::new(database.connection_mut(), &signer).unwrap();
        runtime.mark_returned(request.action_id).unwrap();
        let receipt_hash = runtime
            .complete(request, "succeeded", &digest, None)
            .unwrap();
        record_ledger_tool_outcome(
            &database,
            request,
            None,
            None,
            execution_ledger::ActionState::Running,
            execution_ledger::ExecutionEventBody::Observation {
                summary_digest: digest,
                artifact_refs: vec![],
            },
        );
        assert_eq!(
            freeze_terminal_attempt(&*database, &signer.0, &run_id, &id).unwrap_err(),
            TraceEvaluationError::IncompleteTrace
        );
        record_ledger_tool_outcome(
            &database,
            request,
            None,
            None,
            execution_ledger::ActionState::Succeeded,
            execution_ledger::ExecutionEventBody::ToolReceipt {
                receipt_action_id: id.clone(),
                receipt_hash,
            },
        );
        let frozen = freeze_terminal_attempt(&*database, &signer.0, &run_id, &id).unwrap();
        let mut contract = terminal_contract();
        for candidate in &requests {
            let digest = evohime_receipts::runtime::canonical_call_hash(
                &candidate.tool_name,
                &candidate.normalized_scope,
                &candidate.input,
            )
            .unwrap();
            contract.assertions[0].rule = TraceAssertionRule::ExactCallDigests {
                digests: vec![digest],
            };
            assert_eq!(
                frozen.evaluate(&contract).unwrap().outcome == TraceEvaluationOutcome::Passed,
                candidate.action_id == request.action_id
            );
        }
    }
}
