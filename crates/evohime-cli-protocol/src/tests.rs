use super::auth::{challenge_nonce, ready_generation, validate_event_generation};
use super::CoreClient;
use evohime_desktop_ipc::{generated, session, transport};
use prost::Message;
use std::time::{SystemTime, UNIX_EPOCH};
use tokio::io::duplex;

const TEST_NONCE: &str = "abababababababababababababababababababababababababababababababab";

fn test_expiry() -> u64 {
    let now_ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("system clock after Unix epoch")
        .as_millis();
    u64::try_from(now_ms)
        .expect("test clock fits in u64")
        .saturating_add(30_000)
}

fn event_with_auth_challenge(sequence_id: u64) -> generated::EventEnvelope {
    generated::EventEnvelope {
        protocol: Some(generated::ProtocolVersion { major: 1, minor: 0 }),
        sequence_id,
        task_id: String::new(),
        event_type: "auth.challenge".into(),
        payload: Vec::new(),
        core_instance_id: String::new(),
        session_epoch: 7,
        event: Some(generated::event_envelope::Event::AuthChallenge(
            generated::AuthChallenge {
                nonce: TEST_NONCE.into(),
                expires_at_ms: test_expiry(),
            },
        )),
    }
}

fn ready_event(sequence_id: u64) -> generated::EventEnvelope {
    generated::EventEnvelope {
        protocol: Some(generated::ProtocolVersion { major: 1, minor: 0 }),
        sequence_id,
        task_id: String::new(),
        event_type: "core.ready".into(),
        payload: Vec::new(),
        core_instance_id: "core-test".into(),
        session_epoch: 8,
        event: Some(generated::event_envelope::Event::Ready(generated::Ready {
            protocol: Some(generated::ProtocolVersion { major: 1, minor: 0 }),
            core_version: "test".into(),
            core_info: None,
        })),
    }
}

#[test]
fn rejects_ready_event_without_generation_identity() {
    let mut event = ready_event(42);
    event.core_instance_id.clear();
    assert_eq!(
        ready_generation(&event).unwrap_err(),
        "authentication_failed: Core generation is invalid"
    );

    let mut event = ready_event(42);
    event.session_epoch = 0;
    assert_eq!(
        ready_generation(&event).unwrap_err(),
        "authentication_failed: Core generation is invalid"
    );
}

#[test]
fn rejects_events_from_another_core_generation() {
    let mut event = ready_event(43);
    event.core_instance_id = "other-core".into();
    assert_eq!(
        validate_event_generation(&event, "core-test", 8).unwrap_err(),
        "protocol_error: Core generation changed"
    );

    let mut event = ready_event(43);
    event.session_epoch = 9;
    assert_eq!(
        validate_event_generation(&event, "core-test", 8).unwrap_err(),
        "protocol_error: Core generation changed"
    );
}

#[test]
fn rejects_malformed_auth_challenge() {
    let mut event = event_with_auth_challenge(1);
    if let Some(generated::event_envelope::Event::AuthChallenge(challenge)) = &mut event.event {
        challenge.nonce = "nonce-1".into();
    } else {
        panic!("expected auth challenge");
    }
    assert_eq!(
        challenge_nonce(&event).unwrap_err(),
        "authentication_failed: challenge invalid"
    );

    if let Some(generated::event_envelope::Event::AuthChallenge(challenge)) = &mut event.event {
        challenge.nonce = TEST_NONCE.into();
        challenge.expires_at_ms = 0;
    } else {
        panic!("expected auth challenge");
    }
    assert_eq!(
        challenge_nonce(&event).unwrap_err(),
        "authentication_failed: challenge invalid"
    );
}

#[test]
fn rejects_expired_auth_challenge() {
    let mut event = event_with_auth_challenge(1);
    if let Some(generated::event_envelope::Event::AuthChallenge(challenge)) = &mut event.event {
        challenge.expires_at_ms = 1;
    } else {
        panic!("expected auth challenge");
    }
    assert_eq!(
        challenge_nonce(&event).unwrap_err(),
        "authentication_failed: challenge invalid"
    );
}

#[tokio::test(flavor = "current_thread")]
async fn authenticates_and_sends_commands_over_duplex_transport() {
    let context =
        session::LaunchContext::generate(String::new(), String::new(), 1).expect("test context");
    let expected_secret = context.secret.clone();
    let (client_stream, server_stream) = duplex(16 * 1024);
    let server = tokio::spawn(async move {
        let (mut reader, mut writer) = tokio::io::split(server_stream);
        transport::write_frame(&mut writer, &event_with_auth_challenge(41).encode_to_vec())
            .await
            .expect("write challenge");

        let handshake_payload = transport::read_frame(&mut reader)
            .await
            .expect("read handshake");
        let handshake = generated::CommandEnvelope::decode(handshake_payload.as_slice())
            .expect("decode handshake");
        let generated::command_envelope::Command::Handshake(handshake) =
            handshake.command.expect("handshake command")
        else {
            panic!("expected handshake command");
        };
        assert_eq!(handshake.client_role, "cli");
        assert_eq!(handshake.client_id, handshake.session_id);
        assert_eq!(handshake.last_event_sequence, 40);
        assert_eq!(
            handshake.capabilities,
            [
                "headless-cli",
                "replay",
                "resync",
                "local-assistant-bridge-v1",
                "ordinary_chat_signed_followup",
                "ordinary_chat_signed_selected_followup_v1",
                "ordinary_chat_selected_seed",
                "ordinary_chat_permission_modes_v1",
                "ordinary_chat_readback_v1"
            ]
        );
        assert_eq!(
            handshake.proof,
            expected_secret.proof("cli", &handshake.client_id, TEST_NONCE)
        );

        transport::write_frame(&mut writer, &ready_event(42).encode_to_vec())
            .await
            .expect("write ready");

        let start_payload = transport::read_frame(&mut reader)
            .await
            .expect("read start");
        let start =
            generated::CommandEnvelope::decode(start_payload.as_slice()).expect("decode start");
        assert_eq!(start.client_id, handshake.client_id);
        assert_eq!(start.core_instance_id, "core-test");
        assert_eq!(start.session_epoch, 8);
        let generated::command_envelope::Command::StartTask(start) =
            start.command.expect("start command")
        else {
            panic!("expected start command");
        };
        assert_eq!(start.task_id, "task-1");
        assert_eq!(start.prompt, "hello");
        assert_eq!(start.workspace_path, "/workspace");
        assert_eq!(start.execution_kind, "agent");

        let workflow_payload = transport::read_frame(&mut reader)
            .await
            .expect("read workflow");
        let workflow = generated::CommandEnvelope::decode(workflow_payload.as_slice())
            .expect("decode workflow");
        assert_eq!(workflow.client_id, handshake.client_id);
        assert_eq!(workflow.core_instance_id, "core-test");
        assert_eq!(workflow.session_epoch, 8);
        let generated::command_envelope::Command::StartWorkflow(workflow) =
            workflow.command.expect("workflow command")
        else {
            panic!("expected workflow command");
        };
        assert_eq!(workflow.task_id, "workflow-task");
        assert_eq!(workflow.template_id, "template-1");
        assert_eq!(workflow.workspace_path, "/workspace");
        assert!(!workflow.idempotency_key.is_empty());

        let stop_payload = transport::read_frame(&mut reader).await.expect("read stop");
        let stop =
            generated::CommandEnvelope::decode(stop_payload.as_slice()).expect("decode stop");
        assert_eq!(stop.client_id, handshake.client_id);
        assert_eq!(stop.core_instance_id, "core-test");
        assert_eq!(stop.session_epoch, 8);
        let generated::command_envelope::Command::StopTask(stop) =
            stop.command.expect("stop command")
        else {
            panic!("expected stop command");
        };
        assert_eq!(stop.task_id, "workflow-task");

        let snapshot_payload = transport::read_frame(&mut reader)
            .await
            .expect("read snapshot");
        let snapshot = generated::CommandEnvelope::decode(snapshot_payload.as_slice())
            .expect("decode snapshot");
        assert_eq!(snapshot.client_id, handshake.client_id);
        assert_eq!(snapshot.core_instance_id, "core-test");
        assert_eq!(snapshot.session_epoch, 8);
        let generated::command_envelope::Command::GetTaskSnapshot(snapshot) =
            snapshot.command.expect("snapshot command")
        else {
            panic!("expected snapshot command");
        };
        assert_eq!(snapshot.project_id, "");
        assert_eq!(snapshot.task_id, "workflow-task");
        transport::write_frame(
            &mut writer,
            &generated::EventEnvelope {
                protocol: Some(generated::ProtocolVersion { major: 1, minor: 0 }),
                sequence_id: 44,
                task_id: "workflow-task".into(),
                event_type: "approval.required".into(),
                payload: Vec::new(),
                core_instance_id: "core-test".into(),
                session_epoch: 8,
                event: None,
            }
            .encode_to_vec(),
        )
        .await
        .expect("write approval event");
        transport::write_frame(
            &mut writer,
            &generated::EventEnvelope {
                protocol: Some(generated::ProtocolVersion { major: 1, minor: 0 }),
                sequence_id: 45,
                task_id: "other-task".into(),
                event_type: "task.snapshot".into(),
                payload: Vec::new(),
                core_instance_id: "core-test".into(),
                session_epoch: 8,
                event: None,
            }
            .encode_to_vec(),
        )
        .await
        .expect("write unrelated snapshot");
        transport::write_frame(
            &mut writer,
            &generated::EventEnvelope {
                protocol: Some(generated::ProtocolVersion { major: 1, minor: 0 }),
                sequence_id: 46,
                task_id: "workflow-task".into(),
                event_type: "task.progress".into(),
                payload: Vec::new(),
                core_instance_id: "core-test".into(),
                session_epoch: 8,
                event: None,
            }
            .encode_to_vec(),
        )
        .await
        .expect("write interleaved event");
        transport::write_frame(
            &mut writer,
            &generated::EventEnvelope {
                protocol: Some(generated::ProtocolVersion { major: 1, minor: 0 }),
                sequence_id: 47,
                task_id: "workflow-task".into(),
                event_type: "task.snapshot".into(),
                payload: Vec::new(),
                core_instance_id: "core-test".into(),
                session_epoch: 8,
                event: None,
            }
            .encode_to_vec(),
        )
        .await
        .expect("write snapshot");

        let approval_payload = transport::read_frame(&mut reader)
            .await
            .expect("read approval decision");
        let approval = generated::CommandEnvelope::decode(approval_payload.as_slice())
            .expect("decode approval decision");
        assert_eq!(approval.client_id, handshake.client_id);
        assert_eq!(approval.core_instance_id, "core-test");
        assert_eq!(approval.session_epoch, 8);
        let generated::command_envelope::Command::ResolveApproval(approval) =
            approval.command.expect("approval command")
        else {
            panic!("expected approval command");
        };
        assert_eq!(approval.approval_id, "4b67fc86-a06a-4ce6-b08a-4b856e1e4197");
        assert!(approval.granted);
        assert!(!approval.idempotency_key.is_empty());
        assert!(!approval.cancel);
    });

    let mut client = CoreClient::connect(client_stream, &context, 40)
        .await
        .expect("client authentication");
    assert_eq!(client.sequence(), 42);
    assert!(!client.selected_permission_modes_supported);
    client
        .start("task-1".into(), "hello".into(), "/workspace".into())
        .await
        .expect("start task");
    client
        .start_workflow(
            "workflow-task".into(),
            "template-1".into(),
            "/workspace".into(),
        )
        .await
        .expect("start workflow");
    client
        .stop("workflow-task".into())
        .await
        .expect("stop task");
    let snapshot = client
        .snapshot("workflow-task".into())
        .await
        .expect("snapshot task");
    assert_eq!(snapshot.event_type, "task.snapshot");
    assert_eq!(client.sequence(), 47);
    client
        .resolve_approval("4b67fc86-a06a-4ce6-b08a-4b856e1e4197".into(), true)
        .await
        .expect("resolve tool approval");
    server.await.expect("server task");
}

#[tokio::test(flavor = "current_thread")]
async fn rejects_invalid_launch_context_before_transport_use() {
    let mut context =
        session::LaunchContext::generate(String::new(), String::new(), 1).expect("test context");
    context.pipe_name = "invalid".into();
    let (client_stream, _server_stream) = duplex(1024);

    let result = CoreClient::connect(client_stream, &context, 0).await;

    assert_eq!(
        result.err().as_deref(),
        Some("authentication_failed: invalid launch context")
    );
}

#[tokio::test(flavor = "current_thread")]
async fn local_assistant_status_signs_exact_challenge_without_transmitting_private_key() {
    use ring::signature::{Ed25519KeyPair, KeyPair};
    use serde_json::json;
    let context = session::LaunchContext::generate(String::new(), String::new(), 1).unwrap();
    let expected_secret = context.secret.clone();
    let pkcs8 = Ed25519KeyPair::generate_pkcs8(&ring::rand::SystemRandom::new()).unwrap();
    let private_hex = hex::encode(pkcs8.as_ref());
    let keypair = Ed25519KeyPair::from_pkcs8(pkcs8.as_ref()).unwrap();
    let public = keypair.public_key().as_ref().to_vec();
    let connection = "local-assistant-aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa";
    let (client_stream, server_stream) = duplex(16 * 1024);
    let server = tokio::spawn(async move {
        let (mut reader, mut writer) = tokio::io::split(server_stream);
        transport::write_frame(&mut writer, &event_with_auth_challenge(1).encode_to_vec())
            .await
            .unwrap();
        let data = transport::read_frame(&mut reader).await.unwrap();
        let envelope = generated::CommandEnvelope::decode(data.as_slice()).unwrap();
        let Some(generated::command_envelope::Command::Handshake(handshake)) = envelope.command
        else {
            panic!("handshake")
        };
        assert_eq!(
            handshake.proof,
            expected_secret.proof("cli", &handshake.client_id, TEST_NONCE)
        );
        transport::write_frame(&mut writer, &ready_event(2).encode_to_vec())
            .await
            .unwrap();
        let data = transport::read_frame(&mut reader).await.unwrap();
        let envelope = generated::CommandEnvelope::decode(data.as_slice()).unwrap();
        let Some(generated::command_envelope::Command::RemoteConversationChannels(challenge)) =
            envelope.command
        else {
            panic!("challenge")
        };
        assert_eq!(challenge.operation, "local_bridge.challenge");
        assert_eq!(challenge.connection_id, connection);
        assert!(challenge.payload.is_empty());
        let reply = |request_id: &str, result: serde_json::Value| {
            let mut event = ready_event(0);
            event.event_type = "local_assistant_bridge.result".into();
            event.event = None;
            event.payload = serde_json::to_vec(
                &json!({"accepted":true,"request_id":request_id,"result":result}),
            )
            .unwrap();
            event
        };
        transport::write_frame(
            &mut writer,
            &reply(
                &envelope.request_id,
                json!({"connection_id":connection,"version":2,"nonce":TEST_NONCE}),
            )
            .encode_to_vec(),
        )
        .await
        .unwrap();
        let data = transport::read_frame(&mut reader).await.unwrap();
        let envelope = generated::CommandEnvelope::decode(data.as_slice()).unwrap();
        let Some(generated::command_envelope::Command::RemoteConversationChannels(status)) =
            envelope.command
        else {
            panic!("status")
        };
        assert_eq!(status.operation, "local_bridge.status");
        assert_eq!(status.connection_id, connection);
        assert_eq!(status.expected_version, 2);
        let payload: serde_json::Value = serde_json::from_slice(&status.payload).unwrap();
        assert_eq!(payload.as_object().unwrap().len(), 1);
        let signature = hex::decode(payload["signature"].as_str().unwrap()).unwrap();
        let message = session::local_assistant_status_challenge_message(
            connection,
            &handshake.client_id,
            2,
            &envelope.request_id,
            TEST_NONCE,
        );
        ring::signature::UnparsedPublicKey::new(&ring::signature::ED25519, public)
            .verify(&message, &signature)
            .unwrap();
        transport::write_frame(
            &mut writer,
            &reply(
                &envelope.request_id,
                json!({"schema_version":1,"observed_at_ms":100,"project_id":"allowed","label":"Fixture",
                    "paused":false,"queen_status":"active","reason_code":null,"active_agents":1,"attention_count":0,
                    "survey_stale":false,"last_scan_ms":null,"capabilities":["project_status"],"private_path":"secret"}),
            )
            .encode_to_vec(),
        )
        .await
        .unwrap();
    });
    let mut client = CoreClient::connect(client_stream, &context, 0)
        .await
        .unwrap();
    let actual = client
        .local_bridge_status(connection, &private_hex)
        .await
        .unwrap();
    assert_eq!(actual["project_id"], "allowed");
    assert!(actual.get("private_path").is_none());
    assert_eq!(actual["capabilities"], json!(["project_status"]));
    server.await.unwrap();
}

#[tokio::test(flavor = "current_thread")]
async fn proposal_operations_sign_command_id_and_goal_digest_with_fresh_challenges() {
    use ring::signature::{Ed25519KeyPair, KeyPair};
    use serde_json::json;
    let context = session::LaunchContext::generate(String::new(), String::new(), 1).unwrap();
    let pkcs8 = Ed25519KeyPair::generate_pkcs8(&ring::rand::SystemRandom::new()).unwrap();
    let private_hex = hex::encode(pkcs8.as_ref());
    let keypair = Ed25519KeyPair::from_pkcs8(pkcs8.as_ref()).unwrap();
    let public = keypair.public_key().as_ref().to_vec();
    let connection = "local-assistant-aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa";
    let id = "bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb";
    let goal = "Проверить сборку\nwithout executing";
    let operations = [
        "local_bridge.submit_proposal",
        "local_bridge.get_proposal_status",
        "local_bridge.cancel_proposal",
    ];
    let (client_stream, server_stream) = duplex(16 * 1024);
    let server = tokio::spawn(async move {
        let (mut reader, mut writer) = tokio::io::split(server_stream);
        transport::write_frame(&mut writer, &event_with_auth_challenge(1).encode_to_vec())
            .await
            .unwrap();
        let data = transport::read_frame(&mut reader).await.unwrap();
        let envelope = generated::CommandEnvelope::decode(data.as_slice()).unwrap();
        let Some(generated::command_envelope::Command::Handshake(handshake)) = envelope.command
        else {
            panic!("handshake")
        };
        transport::write_frame(&mut writer, &ready_event(2).encode_to_vec())
            .await
            .unwrap();
        let reply = |request_id: &str, result: serde_json::Value| {
            let mut event = ready_event(0);
            event.event_type = "local_assistant_bridge.result".into();
            event.event = None;
            event.payload = serde_json::to_vec(
                &json!({"accepted":true,"request_id":request_id,"result":result}),
            )
            .unwrap();
            event
        };
        for (i, operation) in operations.into_iter().enumerate() {
            let data = transport::read_frame(&mut reader).await.unwrap();
            let envelope = generated::CommandEnvelope::decode(data.as_slice()).unwrap();
            let Some(generated::command_envelope::Command::RemoteConversationChannels(challenge)) =
                envelope.command
            else {
                panic!("challenge")
            };
            assert_eq!(challenge.operation, "local_bridge.challenge");
            assert_eq!(challenge.connection_id, connection);
            assert!(challenge.payload.is_empty());
            let nonce = hex::encode([u8::try_from(i + 1).unwrap(); 32]);
            transport::write_frame(
                &mut writer,
                &reply(
                    &envelope.request_id,
                    json!({"connection_id":connection,"version":2,"nonce":nonce}),
                )
                .encode_to_vec(),
            )
            .await
            .unwrap();
            let data = transport::read_frame(&mut reader).await.unwrap();
            let envelope = generated::CommandEnvelope::decode(data.as_slice()).unwrap();
            let Some(generated::command_envelope::Command::RemoteConversationChannels(call)) =
                envelope.command
            else {
                panic!("proposal")
            };
            assert_eq!(call.operation, operation);
            assert_eq!(call.connection_id, connection);
            assert_eq!(call.expected_version, 2);
            let payload: serde_json::Value = serde_json::from_slice(&call.payload).unwrap();
            assert_eq!(payload["proposal_id"], id);
            assert_eq!(
                payload.as_object().unwrap().len(),
                if i == 0 { 3 } else { 2 }
            );
            assert!(payload.get("private_key").is_none());
            assert!(payload.get("project_id").is_none());
            let digest = if i == 0 {
                assert_eq!(payload["goal"], goal);
                hex::encode(ring::digest::digest(&ring::digest::SHA256, goal.as_bytes()).as_ref())
            } else {
                assert!(payload.get("goal").is_none());
                String::new()
            };
            let signature = hex::decode(payload["signature"].as_str().unwrap()).unwrap();
            let message = session::local_assistant_proposal_challenge_message(
                connection,
                &handshake.client_id,
                2,
                &envelope.request_id,
                &nonce,
                operation,
                id,
                &digest,
            );
            let verifier =
                ring::signature::UnparsedPublicKey::new(&ring::signature::ED25519, &public);
            verifier.verify(&message, &signature).unwrap();
            let different = session::local_assistant_proposal_challenge_message(
                connection,
                &handshake.client_id,
                2,
                &envelope.request_id,
                &nonce,
                "local_bridge.owner_approve",
                id,
                &digest,
            );
            assert!(verifier.verify(&different, &signature).is_err());
            let different = session::local_assistant_proposal_challenge_message(
                connection,
                &handshake.client_id,
                2,
                &envelope.request_id,
                &nonce,
                operation,
                "cccccccc-cccc-4ccc-8ccc-cccccccccccc",
                &digest,
            );
            assert!(verifier.verify(&different, &signature).is_err());
            let different = session::local_assistant_proposal_challenge_message(
                connection,
                &handshake.client_id,
                2,
                &envelope.request_id,
                &nonce,
                operation,
                id,
                "different_goal_digest",
            );
            assert!(verifier.verify(&different, &signature).is_err());
            transport::write_frame(&mut writer,&reply(&envelope.request_id,json!({"proposal_id":id,"project_id":"only-granted","state":if i==2 {"cancelled"} else {"pending"},"created_at_ms":5,"updated_at_ms":6,"goal":"DO NOT EXPOSE"})).encode_to_vec()).await.unwrap();
        }
    });
    let mut client = CoreClient::connect(client_stream, &context, 0)
        .await
        .unwrap();
    let submitted = client
        .local_bridge_submit_proposal(connection, &private_hex, id, goal)
        .await
        .unwrap();
    assert_eq!(submitted["state"], "pending");
    assert!(submitted.get("goal").is_none());
    let queried = client
        .local_bridge_get_proposal_status(connection, &private_hex, id)
        .await
        .unwrap();
    assert_eq!(queried["proposal_id"], id);
    let cancelled = client
        .local_bridge_cancel_proposal(connection, &private_hex, id)
        .await
        .unwrap();
    assert_eq!(cancelled["state"], "cancelled");
    server.await.unwrap();
}

#[tokio::test(flavor = "current_thread")]
async fn full_hive_status_and_proposal_operations_sign_the_exact_project_target() {
    use ring::signature::{Ed25519KeyPair, KeyPair};
    use serde_json::json;
    let context = session::LaunchContext::generate(String::new(), String::new(), 1).unwrap();
    let pkcs8 = Ed25519KeyPair::generate_pkcs8(&ring::rand::SystemRandom::new()).unwrap();
    let private_hex = hex::encode(pkcs8.as_ref());
    let keypair = Ed25519KeyPair::from_pkcs8(pkcs8.as_ref()).unwrap();
    let public = keypair.public_key().as_ref().to_vec();
    let connection = "local-assistant-aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa";
    let proposal_id = "bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb";
    let project = "project-a";
    let goal = "Проверить проект";
    let operations = [
        "local_bridge.status",
        "local_bridge.submit_proposal",
        "local_bridge.get_proposal_status",
        "local_bridge.cancel_proposal",
        "local_bridge.hive_lifecycle",
        "local_bridge.hive_lifecycle",
        "local_bridge.status",
    ];
    let lifecycle_ids = [
        "cccccccc-cccc-4ccc-8ccc-cccccccccccc",
        "dddddddd-dddd-4ddd-8ddd-dddddddddddd",
    ];
    let (client_stream, server_stream) = duplex(16 * 1024);
    let server = tokio::spawn(async move {
        let (mut reader, mut writer) = tokio::io::split(server_stream);
        transport::write_frame(&mut writer, &event_with_auth_challenge(1).encode_to_vec())
            .await
            .unwrap();
        let data = transport::read_frame(&mut reader).await.unwrap();
        let envelope = generated::CommandEnvelope::decode(data.as_slice()).unwrap();
        let Some(generated::command_envelope::Command::Handshake(handshake)) = envelope.command
        else {
            panic!("handshake")
        };
        transport::write_frame(&mut writer, &ready_event(2).encode_to_vec())
            .await
            .unwrap();
        let reply = |request_id: &str, result: serde_json::Value| {
            let mut event = ready_event(0);
            event.event_type = "local_assistant_bridge.result".into();
            event.event = None;
            event.payload = serde_json::to_vec(
                &json!({"accepted":true,"request_id":request_id,"result":result}),
            )
            .unwrap();
            event
        };
        for (i, operation) in operations.into_iter().enumerate() {
            let data = transport::read_frame(&mut reader).await.unwrap();
            let envelope = generated::CommandEnvelope::decode(data.as_slice()).unwrap();
            let Some(generated::command_envelope::Command::RemoteConversationChannels(challenge)) =
                envelope.command
            else {
                panic!("challenge")
            };
            assert_eq!(challenge.operation, "local_bridge.challenge");
            assert!(challenge.payload.is_empty());
            let nonce = hex::encode([u8::try_from(i + 1).unwrap(); 32]);
            transport::write_frame(
                &mut writer,
                &reply(
                    &envelope.request_id,
                    json!({"connection_id":connection,"version":3,"nonce":nonce}),
                )
                .encode_to_vec(),
            )
            .await
            .unwrap();
            let data = transport::read_frame(&mut reader).await.unwrap();
            let envelope = generated::CommandEnvelope::decode(data.as_slice()).unwrap();
            let Some(generated::command_envelope::Command::RemoteConversationChannels(call)) =
                envelope.command
            else {
                panic!("bridge call")
            };
            assert_eq!(call.operation, operation);
            assert_eq!(call.expected_version, 3);
            let payload: serde_json::Value = serde_json::from_slice(&call.payload).unwrap();
            assert_eq!(payload["project_id"], project);
            let lifecycle = operation == "local_bridge.hive_lifecycle";
            let lifecycle_action = if i == 4 { "pause" } else { "resume" };
            let action_id = if operation == "local_bridge.status" {
                ""
            } else if lifecycle {
                lifecycle_ids[i - 4]
            } else {
                proposal_id
            };
            if lifecycle {
                assert_eq!(payload["operation_id"], action_id);
                assert_eq!(payload["action"], lifecycle_action);
            } else if !action_id.is_empty() {
                assert_eq!(payload["proposal_id"], proposal_id);
            }
            let digest = if lifecycle {
                hex::encode(
                    ring::digest::digest(&ring::digest::SHA256, lifecycle_action.as_bytes())
                        .as_ref(),
                )
            } else if operation == "local_bridge.submit_proposal" {
                assert_eq!(payload["goal"], goal);
                hex::encode(ring::digest::digest(&ring::digest::SHA256, goal.as_bytes()).as_ref())
            } else {
                String::new()
            };
            let signature = hex::decode(payload["signature"].as_str().unwrap()).unwrap();
            let message = session::local_assistant_project_challenge_message(
                connection,
                &handshake.client_id,
                3,
                &envelope.request_id,
                &nonce,
                operation,
                project,
                action_id,
                &digest,
            );
            let verifier =
                ring::signature::UnparsedPublicKey::new(&ring::signature::ED25519, &public);
            verifier.verify(&message, &signature).unwrap();
            let other = session::local_assistant_project_challenge_message(
                connection,
                &handshake.client_id,
                3,
                &envelope.request_id,
                &nonce,
                operation,
                "other-project",
                action_id,
                &digest,
            );
            assert!(verifier.verify(&other, &signature).is_err());
            let result = if lifecycle {
                json!({"schema_version":1,"operation_id":action_id,"project_id":project,"action":lifecycle_action,"paused":lifecycle_action=="pause","settings_revision":9,"observed_at_ms":200,"secret":"redact"})
            } else if action_id.is_empty() {
                json!({"schema_version":1,"observed_at_ms":100,"project_id":if i==6 {"wrong-project"} else {project},"label":"Fixture","paused":false,"queen_status":"active","reason_code":null,"active_agents":1,"attention_count":0,"survey_stale":false,"last_scan_ms":null,"capabilities":["project_status","submit_proposal","get_proposal_status","cancel_proposal"]})
            } else {
                json!({"proposal_id":proposal_id,"project_id":project,"state":if i==3 {"cancelled"} else {"pending"},"created_at_ms":5,"updated_at_ms":6})
            };
            transport::write_frame(
                &mut writer,
                &reply(&envelope.request_id, result).encode_to_vec(),
            )
            .await
            .unwrap();
        }
    });
    let mut client = CoreClient::connect(client_stream, &context, 0)
        .await
        .unwrap();
    assert_eq!(
        client
            .local_bridge_status_for_project(connection, &private_hex, Some(project))
            .await
            .unwrap()["project_id"],
        project
    );
    assert_eq!(
        client
            .local_bridge_submit_proposal_for_project(
                connection,
                &private_hex,
                proposal_id,
                goal,
                Some(project)
            )
            .await
            .unwrap()["project_id"],
        project
    );
    assert_eq!(
        client
            .local_bridge_get_proposal_status_for_project(
                connection,
                &private_hex,
                proposal_id,
                Some(project)
            )
            .await
            .unwrap()["proposal_id"],
        proposal_id
    );
    assert_eq!(
        client
            .local_bridge_cancel_proposal_for_project(
                connection,
                &private_hex,
                proposal_id,
                Some(project)
            )
            .await
            .unwrap()["state"],
        "cancelled"
    );
    let paused = client
        .local_bridge_hive_lifecycle(connection, &private_hex, project, lifecycle_ids[0], "pause")
        .await
        .unwrap();
    assert_eq!(paused["paused"], true);
    assert!(paused.get("secret").is_none());
    assert_eq!(
        client
            .local_bridge_hive_lifecycle(
                connection,
                &private_hex,
                project,
                lifecycle_ids[1],
                "resume"
            )
            .await
            .unwrap()["paused"],
        false
    );
    assert!(client
        .local_bridge_status_for_project(connection, &private_hex, Some(project))
        .await
        .is_err());
    server.await.unwrap();
}

#[tokio::test(flavor = "current_thread")]
async fn global_hive_autonomy_signs_expected_revision_and_checks_typed_drain_receipt() {
    use ring::signature::{Ed25519KeyPair, KeyPair, UnparsedPublicKey, ED25519};
    use serde_json::json;
    let context = session::LaunchContext::generate(String::new(), String::new(), 1).unwrap();
    let pkcs8 = Ed25519KeyPair::generate_pkcs8(&ring::rand::SystemRandom::new()).unwrap();
    let private_hex = hex::encode(pkcs8.as_ref());
    let keypair = Ed25519KeyPair::from_pkcs8(pkcs8.as_ref()).unwrap();
    let public = keypair.public_key().as_ref().to_vec();
    let connection = "local-assistant-aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa";
    let ids = [
        "bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb",
        "cccccccc-cccc-4ccc-8ccc-cccccccccccc",
    ];
    let (client_stream, server_stream) = duplex(16 * 1024);
    let server = tokio::spawn(async move {
        let (mut reader, mut writer) = tokio::io::split(server_stream);
        transport::write_frame(&mut writer, &event_with_auth_challenge(1).encode_to_vec())
            .await
            .unwrap();
        let data = transport::read_frame(&mut reader).await.unwrap();
        let handshake_envelope = generated::CommandEnvelope::decode(data.as_slice()).unwrap();
        let Some(generated::command_envelope::Command::Handshake(handshake)) =
            handshake_envelope.command
        else {
            panic!("handshake")
        };
        transport::write_frame(&mut writer, &ready_event(2).encode_to_vec())
            .await
            .unwrap();
        for (index, action) in ["status", "drain"].into_iter().enumerate() {
            let data = transport::read_frame(&mut reader).await.unwrap();
            let challenge_envelope = generated::CommandEnvelope::decode(data.as_slice()).unwrap();
            let Some(generated::command_envelope::Command::RemoteConversationChannels(challenge)) =
                challenge_envelope.command
            else {
                panic!("challenge")
            };
            assert_eq!(challenge.operation, "local_bridge.challenge");
            let nonce = hex::encode([u8::try_from(index + 1).unwrap(); 32]);
            let reply = |request_id: &str, result: serde_json::Value| {
                let mut event = ready_event(0);
                event.event_type = "local_assistant_bridge.result".into();
                event.event = None;
                event.payload = serde_json::to_vec(
                    &json!({"accepted":true,"request_id":request_id,"result":result}),
                )
                .unwrap();
                event
            };
            transport::write_frame(
                &mut writer,
                &reply(
                    &challenge_envelope.request_id,
                    json!({"connection_id":connection,"version":3,"nonce":nonce}),
                )
                .encode_to_vec(),
            )
            .await
            .unwrap();
            let data = transport::read_frame(&mut reader).await.unwrap();
            let call_envelope = generated::CommandEnvelope::decode(data.as_slice()).unwrap();
            let Some(generated::command_envelope::Command::RemoteConversationChannels(call)) =
                call_envelope.command
            else {
                panic!("autonomy call")
            };
            assert_eq!(call.operation, "local_bridge.hive_autonomy");
            let payload: serde_json::Value = serde_json::from_slice(&call.payload).unwrap();
            assert_eq!(payload["operation_id"], ids[index]);
            assert_eq!(payload["action"], action);
            let expected = 5;
            assert_eq!(payload["expected_settings_revision"], expected);
            let digest_input = format!("{action}\0{expected}");
            let digest = hex::encode(
                ring::digest::digest(&ring::digest::SHA256, digest_input.as_bytes()).as_ref(),
            );
            let signature = hex::decode(payload["signature"].as_str().unwrap()).unwrap();
            let message = session::local_assistant_proposal_challenge_message(
                connection,
                &handshake.client_id,
                3,
                &call_envelope.request_id,
                &nonce,
                "local_bridge.hive_autonomy",
                ids[index],
                &digest,
            );
            UnparsedPublicKey::new(&ED25519, &public)
                .verify(&message, &signature)
                .unwrap();
            let result = if action == "status" {
                json!({"schema_version":1,"operation_id":ids[index],"action":"status","mode":"run","settings_revision":5,
                    "autonomous_admission_enabled":true,"proactive_evolution_enabled":true,"autonomous_admission_paused":false,
                    "drain_observation":{"state":"not_draining","idle_confirmed":false,"active_root_tasks":0,"active_child_workers":0,"attention_observations":0,"delivery_status":"unknown","evidence":"coordinator_activity_only"}})
            } else {
                json!({"schema_version":1,"operation_id":ids[index],"action":"drain","state":"applied","expected_settings_revision":5,
                    "settings_revision":6,"observed_at_ms":20,"replayed":false,
                    "read_back":{"mode":"drain","settings_revision":6,"autonomous_admission_enabled":false,
                        "proactive_evolution_enabled":true,"autonomous_admission_paused":true}})
            };
            transport::write_frame(
                &mut writer,
                &reply(&call_envelope.request_id, result).encode_to_vec(),
            )
            .await
            .unwrap();
        }
    });
    let mut client = CoreClient::connect(client_stream, &context, 0)
        .await
        .unwrap();
    let status = client
        .local_bridge_hive_autonomy(connection, &private_hex, ids[0], "status", 5)
        .await
        .unwrap();
    assert_eq!(status["mode"], "run");
    assert_eq!(status["settings_revision"], 5);
    let drain = client
        .local_bridge_hive_autonomy(connection, &private_hex, ids[1], "drain", 5)
        .await
        .unwrap();
    assert_eq!(drain["state"], "applied");
    assert_eq!(drain["read_back"]["mode"], "drain");
    server.await.unwrap();
}

#[tokio::test]
async fn ordinary_task_control_signs_exact_goal_and_status_and_redacts_response() {
    use ring::signature::{Ed25519KeyPair, KeyPair, UnparsedPublicKey, ED25519};
    use serde_json::json;

    let context = session::LaunchContext::generate(String::new(), String::new(), 1).unwrap();
    let pkcs8 = Ed25519KeyPair::generate_pkcs8(&ring::rand::SystemRandom::new()).unwrap();
    let private_hex = hex::encode(pkcs8.as_ref());
    let keypair = Ed25519KeyPair::from_pkcs8(pkcs8.as_ref()).unwrap();
    let public = keypair.public_key().as_ref().to_vec();
    let connection = "local-assistant-aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa";
    let operation_id = "bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb";
    let project = format!("shell-project-{}", "c".repeat(64));
    let server_project = project.clone();
    let goal = "Проверь проект read-only";
    let (client_stream, server_stream) = duplex(16 * 1024);
    let server = tokio::spawn(async move {
        let (mut reader, mut writer) = tokio::io::split(server_stream);
        transport::write_frame(&mut writer, &event_with_auth_challenge(1).encode_to_vec())
            .await
            .unwrap();
        let data = transport::read_frame(&mut reader).await.unwrap();
        let envelope = generated::CommandEnvelope::decode(data.as_slice()).unwrap();
        let Some(generated::command_envelope::Command::Handshake(handshake)) = envelope.command
        else {
            panic!("handshake")
        };
        transport::write_frame(&mut writer, &ready_event(2).encode_to_vec())
            .await
            .unwrap();
        let reply = |request_id: &str, result: serde_json::Value| {
            let mut event = ready_event(0);
            event.event_type = "local_assistant_bridge.result".into();
            event.event = None;
            event.payload = serde_json::to_vec(
                &json!({"accepted":true,"request_id":request_id,"result":result}),
            )
            .unwrap();
            event
        };
        for (i, operation) in [
            "local_bridge.control_task_submit",
            "local_bridge.control_task_status",
        ]
        .into_iter()
        .enumerate()
        {
            let data = transport::read_frame(&mut reader).await.unwrap();
            let envelope = generated::CommandEnvelope::decode(data.as_slice()).unwrap();
            let Some(generated::command_envelope::Command::RemoteConversationChannels(challenge)) =
                envelope.command
            else {
                panic!("challenge")
            };
            assert_eq!(challenge.operation, "local_bridge.challenge");
            assert!(challenge.payload.is_empty());
            let nonce = hex::encode([u8::try_from(i + 1).unwrap(); 32]);
            transport::write_frame(
                &mut writer,
                &reply(
                    &envelope.request_id,
                    json!({"connection_id":connection,"version":3,"nonce":nonce}),
                )
                .encode_to_vec(),
            )
            .await
            .unwrap();
            let data = transport::read_frame(&mut reader).await.unwrap();
            let envelope = generated::CommandEnvelope::decode(data.as_slice()).unwrap();
            let Some(generated::command_envelope::Command::RemoteConversationChannels(call)) =
                envelope.command
            else {
                panic!("ordinary call")
            };
            assert_eq!(call.operation, operation);
            assert_eq!(call.expected_version, 3);
            let payload: serde_json::Value = serde_json::from_slice(&call.payload).unwrap();
            assert_eq!(payload["project_id"], server_project);
            assert_eq!(payload["operation_id"], operation_id);
            let digest = if i == 0 {
                assert_eq!(payload["goal"], goal);
                assert_eq!(payload.as_object().unwrap().len(), 4);
                hex::encode(ring::digest::digest(&ring::digest::SHA256, goal.as_bytes()).as_ref())
            } else {
                assert!(payload.get("goal").is_none());
                assert_eq!(payload.as_object().unwrap().len(), 3);
                String::new()
            };
            let signature = hex::decode(payload["signature"].as_str().unwrap()).unwrap();
            let message = session::local_assistant_project_challenge_message(
                connection,
                &handshake.client_id,
                3,
                &envelope.request_id,
                &nonce,
                operation,
                &server_project,
                operation_id,
                &digest,
            );
            let verifier = UnparsedPublicKey::new(&ED25519, &public);
            verifier.verify(&message, &signature).unwrap();
            let other = session::local_assistant_project_challenge_message(
                connection,
                &handshake.client_id,
                3,
                &envelope.request_id,
                &nonce,
                operation,
                &server_project,
                "dddddddd-dddd-4ddd-8ddd-dddddddddddd",
                &digest,
            );
            assert!(verifier.verify(&other, &signature).is_err());
            let result = if i == 0 {
                json!({"schema_version":1,"project_id":server_project,"operation_id":operation_id,
                    "state":"pending","goal":"private fixture"})
            } else {
                json!({"schema_version":1,"project_id":server_project,"operation_id":operation_id,
                    "state":"admitted","task_id":"local-assistant-task-eeeeeeee-eeee-4eee-8eee-eeeeeeeeeeee",
                    "chat_id":"local-assistant-chat-eeeeeeee-eeee-4eee-8eee-eeeeeeeeeeee",
                    "execution_state":"queued","path":"private fixture"})
            };
            transport::write_frame(
                &mut writer,
                &reply(&envelope.request_id, result).encode_to_vec(),
            )
            .await
            .unwrap();
        }
    });
    let mut client = CoreClient::connect(client_stream, &context, 0)
        .await
        .unwrap();
    let receipt = client
        .local_bridge_control_task_submit(connection, &private_hex, &project, operation_id, goal)
        .await
        .unwrap();
    assert_eq!(receipt["state"], "pending");
    assert!(receipt.get("goal").is_none());
    assert!(receipt.get("task_id").is_none());
    let status = client
        .local_bridge_control_task_status(connection, &private_hex, &project, operation_id)
        .await
        .unwrap();
    assert_eq!(status["state"], "admitted");
    assert_eq!(status["execution_state"], "queued");
    assert!(status.get("path").is_none());
    server.await.unwrap();
}

#[tokio::test]
async fn selected_seed_transport_binds_exact_signed_goal_and_settings() {
    use ring::signature::{Ed25519KeyPair, KeyPair, UnparsedPublicKey, ED25519};
    use serde_json::json;

    let context = session::LaunchContext::generate(String::new(), String::new(), 1).unwrap();
    let pkcs8 = Ed25519KeyPair::generate_pkcs8(&ring::rand::SystemRandom::new()).unwrap();
    let private_hex = hex::encode(pkcs8.as_ref());
    let keypair = Ed25519KeyPair::from_pkcs8(pkcs8.as_ref()).unwrap();
    let public = keypair.public_key().as_ref().to_vec();
    let connection = "local-assistant-aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa";
    let operation_id = "bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb";
    let project = format!("shell-project-{}", "c".repeat(64));
    let server_project = project.clone();
    let goal = "Проверь проект";
    let canonical = r#"{"route_id":"aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa","revision":"bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb","provider":"openai_compatible","profile_id":"rout","model":"qwen/qwen4-35b","reasoning_selection":"core_default"}"#;
    let settings: serde_json::Value = serde_json::from_str(canonical).unwrap();
    let server_settings = settings.clone();
    let hash =
        |bytes: &[u8]| hex::encode(ring::digest::digest(&ring::digest::SHA256, bytes).as_ref());
    let expected_settings_digest = hash(canonical.as_bytes());
    let server_digest = expected_settings_digest.clone();
    let (client_stream, server_stream) = duplex(16 * 1024);
    let server =
        tokio::spawn(async move {
            let (mut reader, mut writer) = tokio::io::split(server_stream);
            transport::write_frame(&mut writer, &event_with_auth_challenge(1).encode_to_vec())
                .await
                .unwrap();
            let data = transport::read_frame(&mut reader).await.unwrap();
            let envelope = generated::CommandEnvelope::decode(data.as_slice()).unwrap();
            let Some(generated::command_envelope::Command::Handshake(handshake)) = envelope.command
            else {
                panic!("handshake")
            };
            assert!(handshake
                .capabilities
                .contains(&"ordinary_chat_selected_seed".to_owned()));
            let mut ready = ready_event(2);
            if let Some(generated::event_envelope::Event::Ready(info)) = &mut ready.event {
                info.core_info = Some(generated::CoreInfo {
                    capabilities: vec!["ordinary_chat_selected_seed".into()],
                    ..Default::default()
                });
            }
            transport::write_frame(&mut writer, &ready.encode_to_vec())
                .await
                .unwrap();
            let reply = |request_id: &str, result: serde_json::Value| {
                let mut event = ready_event(0);
                event.event_type = "local_assistant_bridge.result".into();
                event.event = None;
                event.payload = serde_json::to_vec(
                    &json!({"accepted":true,"request_id":request_id,"result":result}),
                )
                .unwrap();
                event
            };
            let nonce = hex::encode([1; 32]);
            let data = transport::read_frame(&mut reader).await.unwrap();
            let envelope = generated::CommandEnvelope::decode(data.as_slice()).unwrap();
            let Some(generated::command_envelope::Command::RemoteConversationChannels(call)) =
                envelope.command
            else {
                panic!("challenge")
            };
            assert_eq!(call.operation, "local_bridge.challenge");
            transport::write_frame(
                &mut writer,
                &reply(
                    &envelope.request_id,
                    json!({"connection_id":connection,"version":3,"nonce":nonce}),
                )
                .encode_to_vec(),
            )
            .await
            .unwrap();
            let data = transport::read_frame(&mut reader).await.unwrap();
            let envelope = generated::CommandEnvelope::decode(data.as_slice()).unwrap();
            let Some(generated::command_envelope::Command::RemoteConversationChannels(call)) =
                envelope.command
            else {
                panic!("selected call")
            };
            assert_eq!(call.operation, "local_bridge.control_task_submit_selected");
            assert_eq!(call.expected_version, 3);
            let payload: serde_json::Value = serde_json::from_slice(&call.payload).unwrap();
            assert_eq!(payload["goal"], goal);
            assert_eq!(payload["settings"], server_settings);
            assert_eq!(payload["project_id"], server_project);
            assert_eq!(payload["operation_id"], operation_id);
            assert_eq!(payload.as_object().unwrap().len(), 5);
            let canonical_intent = format!(
                r#"{{"goal_sha256":"{}","settings":{canonical}}}"#,
                hash(goal.as_bytes())
            );
            let intent = hash(canonical_intent.as_bytes());
            let signed = |digest: &str| {
                session::local_assistant_project_challenge_message(
                    connection,
                    &handshake.client_id,
                    3,
                    &envelope.request_id,
                    &nonce,
                    "local_bridge.control_task_submit_selected",
                    &server_project,
                    operation_id,
                    digest,
                )
            };
            let signature = hex::decode(payload["signature"].as_str().unwrap()).unwrap();
            let verifier = UnparsedPublicKey::new(&ED25519, &public);
            verifier.verify(&signed(&intent), &signature).unwrap();
            assert!(verifier
                .verify(&signed(&hash(goal.as_bytes())), &signature)
                .is_err());
            let mut effective = server_settings;
            effective["permission_mode"] = json!("read_only");
            effective["isolation_mode"] = json!("shared_workspace");
            effective["route_policy"] = json!("verified_free_only");
            transport::write_frame(
            &mut writer,
            &reply(&envelope.request_id, json!({
                "schema_version":1,"project_id":server_project,"operation_id":operation_id,
                "state":"pending","effective_settings":effective,"settings_digest":server_digest
            })).encode_to_vec(),
        ).await.unwrap();
        });
    let mut client = CoreClient::connect(client_stream, &context, 0)
        .await
        .unwrap();
    let receipt = client
        .local_bridge_control_task_submit_selected(
            connection,
            &private_hex,
            &project,
            operation_id,
            goal,
            &settings,
        )
        .await
        .unwrap();
    assert_eq!(receipt["state"], "pending");
    assert_eq!(receipt["settings_digest"], expected_settings_digest);
    assert_eq!(receipt["effective_settings"]["model"], "qwen/qwen4-35b");
    server.await.unwrap();
}
