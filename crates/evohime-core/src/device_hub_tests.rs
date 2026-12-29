use super::*;
use evohime_permissions::{PolicyRule, PolicyRuleSet};
use std::sync::atomic::{AtomicUsize, Ordering};

fn fp(ch: char) -> String {
    ch.to_string().repeat(64)
}

fn sample_action(device_id: &str, generation: u64, principal: DevicePrincipal) -> DeviceAction {
    DeviceAction {
        device_id: device_id.to_owned(),
        capability_id: "status.read".to_owned(),
        args: serde_json::json!({"fields": ["battery"]}),
        task_id: Uuid::new_v4(),
        session_id: None,
        agent_id: None,
        principal,
        deadline_ms: 50_000,
        idempotency_key: format!("key-{}", Uuid::new_v4()),
        expected_generation: generation,
        approval_ref: None,
    }
}

#[tokio::test]
async fn unpaired_device_ip_and_name_never_grant_authority_and_persist_across_restart() {
    let dir = tempfile::tempdir().expect("tempdir");
    let db_path = dir.path().join("events.db");

    let trusted_id;
    let unpaired_id;
    {
        let journal = EventJournal::open(&db_path).expect("journal");
        let service = DeviceHubService::new(journal, PermissionEngine::new());

        let trusted = service
            .add_device(
                &NewDeviceInput {
                    device_id: None,
                    display_name: "Office PC".into(),
                    transport: DeviceTransport::Lan,
                    endpoint: "192.168.1.50:7443".into(),
                    capabilities: vec!["status.read".into()],
                },
                "user",
                1_000,
            )
            .await
            .expect("trusted added");
        trusted_id = trusted.device_id.clone();

        // Adding a device leaves it unpaired and blocks every adapter execution.
        let calls = AtomicUsize::new(0);
        let owner = DevicePrincipal {
            kind: GrantPrincipalKind::User,
            id: "owner".into(),
        };
        let effect = service
            .dispatch_with_adapter(
                &sample_action(&trusted_id, 1, owner.clone()),
                DeviceOperation::Read,
                "status",
                1_050,
                |_ticket| {
                    calls.fetch_add(1, Ordering::SeqCst);
                    DeviceEffect::Unavailable {
                        reason_code: "adapter_missing".into(),
                    }
                },
            )
            .await;
        assert_eq!(
            effect,
            DeviceEffect::Refused {
                reason_code: DeviceRefusalReason::DeviceNotPaired
            }
        );
        assert_eq!(calls.load(Ordering::SeqCst), 0);

        // Pair and authorize the first device.
        service
            .begin_pairing(&trusted_id, &fp('a'), "user", 1_100)
            .await
            .expect("begin pairing");
        let paired = service
            .confirm_pairing(
                &trusted_id,
                &fp('a'),
                Some("keystore:evohime.device.office"),
                true,
                "user",
                1_200,
            )
            .await
            .expect("paired");
        service
            .issue_grant(
                &NewGrantInput {
                    grant_id: None,
                    device_id: paired.device_id.clone(),
                    operation: DeviceOperation::Read,
                    scope: "status".into(),
                    principal_kind: GrantPrincipalKind::User,
                    principal_id: "owner".into(),
                    parent_grant_id: None,
                    max_calls: 5,
                    expires_at_ms: 100_000,
                },
                "user",
                1_300,
            )
            .await
            .expect("grant");

        // Add a second device with the EXACT same display name and IP endpoint.
        let spoof = service
            .add_device(
                &NewDeviceInput {
                    device_id: None,
                    display_name: "Office PC".into(),
                    transport: DeviceTransport::Lan,
                    endpoint: "192.168.1.50:7443".into(),
                    capabilities: vec!["status.read".into()],
                },
                "user",
                1_400,
            )
            .await
            .expect("spoof added");
        unpaired_id = spoof.device_id.clone();

        // Spoofed device with identical IP & name must never execute commands.
        let spoof_effect = service
            .dispatch_with_adapter(
                &sample_action(&unpaired_id, 1, owner.clone()),
                DeviceOperation::Read,
                "status",
                1_500,
                |_ticket| {
                    calls.fetch_add(1, Ordering::SeqCst);
                    DeviceEffect::Unavailable {
                        reason_code: "adapter_missing".into(),
                    }
                },
            )
            .await;
        assert_eq!(
            spoof_effect,
            DeviceEffect::Refused {
                reason_code: DeviceRefusalReason::DeviceNotPaired
            }
        );
        assert_eq!(calls.load(Ordering::SeqCst), 0);

        // Renaming the paired device keeps its trust & grants intact.
        let renamed = service
            .rename_device(&trusted_id, "Studio PC", "user", 1_600)
            .await
            .expect("renamed");
        assert_eq!(renamed.display_name, "Studio PC");
        assert_eq!(renamed.trust_state, TrustState::Trusted);
    }

    // Restart: reopen SQLite with a fresh PermissionEngine and verify persistence.
    {
        let journal = EventJournal::open(db_path).expect("reopen journal");
        let service = DeviceHubService::new(journal, PermissionEngine::new());
        let snapshot = service.snapshot(2_000).await.expect("snapshot");
        assert_eq!(snapshot.devices.len(), 2);

        let trusted_view = snapshot
            .devices
            .iter()
            .find(|d| d.device_id == trusted_id)
            .expect("trusted persisted");
        assert_eq!(trusted_view.display_name, "Studio PC");
        assert_eq!(trusted_view.trust_state, TrustState::Trusted);
        assert_eq!(trusted_view.active_grant_count, 1);
        assert!(trusted_view.commands_allowed);
        assert!(trusted_view.has_secret_ref);

        let unpaired_view = snapshot
            .devices
            .iter()
            .find(|d| d.device_id == unpaired_id)
            .expect("unpaired persisted");
        assert_eq!(unpaired_view.trust_state, TrustState::Unpaired);
        assert_eq!(unpaired_view.active_grant_count, 0);
        assert!(!unpaired_view.commands_allowed);

        // Before syncing active grants into PermissionEngine, deny-by-default blocks dispatch.
        let owner = DevicePrincipal {
            kind: GrantPrincipalKind::User,
            id: "owner".into(),
        };
        let denied_before_sync = service
            .authorize_dispatch(
                &sample_action(&trusted_id, trusted_view.generation, owner.clone()),
                DeviceOperation::Read,
                "status",
                2_100,
            )
            .await;
        assert_eq!(
            denied_before_sync,
            Err(DeviceRefusalReason::PermissionDenied)
        );

        // After syncing active grants, only the paired device with grant passes the gate.
        let synced = service
            .sync_active_grants_to_permissions(2_200)
            .await
            .expect("sync");
        assert_eq!(synced, 1);
        let ticket = service
            .authorize_dispatch(
                &sample_action(&trusted_id, trusted_view.generation, owner),
                DeviceOperation::Read,
                "status",
                2_300,
            )
            .await
            .expect("authorized after restart sync");
        assert_eq!(ticket.device_id, trusted_id);
        assert_eq!(ticket.device_generation, trusted_view.generation);
    }
}

#[tokio::test]
async fn operation_isolation_cross_device_cross_agent_expiry_replay_and_revocation() {
    let dir = tempfile::tempdir().expect("tempdir");
    let journal = EventJournal::open(dir.path().join("events.db")).expect("journal");
    let service = DeviceHubService::new(journal, PermissionEngine::new());

    let dev_a = service
        .add_device(
            &NewDeviceInput {
                device_id: None,
                display_name: "Device A".into(),
                transport: DeviceTransport::Ssh,
                endpoint: "10.0.0.10:22".into(),
                capabilities: vec!["status.read".into(), "relay.toggle".into()],
            },
            "user",
            100,
        )
        .await
        .expect("dev A");
    let dev_b = service
        .add_device(
            &NewDeviceInput {
                device_id: None,
                display_name: "Device B".into(),
                transport: DeviceTransport::Ssh,
                endpoint: "10.0.0.10:22".into(),
                capabilities: vec!["status.read".into()],
            },
            "user",
            100,
        )
        .await
        .expect("dev B");

    service
        .begin_pairing(&dev_a.device_id, &fp('1'), "user", 110)
        .await
        .unwrap();
    let paired_a = service
        .confirm_pairing(&dev_a.device_id, &fp('1'), None, true, "user", 120)
        .await
        .unwrap();

    service
        .begin_pairing(&dev_b.device_id, &fp('2'), "user", 110)
        .await
        .unwrap();
    let paired_b = service
        .confirm_pairing(&dev_b.device_id, &fp('2'), None, true, "user", 120)
        .await
        .unwrap();

    let agent_a = DevicePrincipal {
        kind: GrantPrincipalKind::HiveAgent,
        id: "agent-alpha".into(),
    };
    let agent_b = DevicePrincipal {
        kind: GrantPrincipalKind::HiveAgent,
        id: "agent-beta".into(),
    };

    let parent = service
        .issue_grant(
            &NewGrantInput {
                grant_id: None,
                device_id: paired_a.device_id.clone(),
                operation: DeviceOperation::Read,
                scope: "status".into(),
                principal_kind: GrantPrincipalKind::User,
                principal_id: "owner".into(),
                parent_grant_id: None,
                max_calls: 3,
                expires_at_ms: 5_000,
            },
            "user",
            130,
        )
        .await
        .unwrap();

    // Delegate a narrower grant to agent-alpha.
    let delegated = service
        .delegate_grant(
            &parent.grant_id,
            agent_a.clone(),
            "status/battery",
            2,
            2_000,
            "hive",
            140,
        )
        .await
        .unwrap();
    assert_eq!(delegated.scope, "status/battery");

    // 1. Read grant does not authorize Write or Physical.
    let mut write_action = sample_action(&paired_a.device_id, paired_a.generation, agent_a.clone());
    write_action.capability_id = "relay.toggle".into();
    assert_eq!(
        service
            .authorize_dispatch(&write_action, DeviceOperation::Write, "status/battery", 200)
            .await,
        Err(DeviceRefusalReason::GrantMissingOrInvalid)
    );
    assert_eq!(
        service
            .authorize_dispatch(
                &write_action,
                DeviceOperation::Physical,
                "status/battery",
                200
            )
            .await,
        Err(DeviceRefusalReason::GrantMissingOrInvalid)
    );

    // 2. Cross-agent isolation: agent-beta cannot use agent-alpha's grant.
    assert_eq!(
        service
            .authorize_dispatch(
                &sample_action(&paired_a.device_id, paired_a.generation, agent_b),
                DeviceOperation::Read,
                "status/battery",
                200,
            )
            .await,
        Err(DeviceRefusalReason::GrantPrincipalMismatch)
    );

    // 3. Cross-device isolation: grant for Device A does not work on Device B.
    assert_eq!(
        service
            .authorize_dispatch(
                &sample_action(&paired_b.device_id, paired_b.generation, agent_a.clone()),
                DeviceOperation::Read,
                "status/battery",
                200,
            )
            .await,
        Err(DeviceRefusalReason::GrantMissingOrInvalid)
    );

    // 4. Scope narrowing: agent-alpha cannot widen from status/battery to status.
    assert_eq!(
        service
            .authorize_dispatch(
                &sample_action(&paired_a.device_id, paired_a.generation, agent_a.clone()),
                DeviceOperation::Read,
                "status",
                200,
            )
            .await,
        Err(DeviceRefusalReason::GrantScopeMismatch)
    );

    // 5. Valid dispatch succeeds and blocks exact replay.
    let action = sample_action(&paired_a.device_id, paired_a.generation, agent_a.clone());
    let ticket = service
        .authorize_dispatch(&action, DeviceOperation::Read, "status/battery", 250)
        .await
        .expect("valid delegated dispatch");
    assert_eq!(ticket.grant_id, delegated.grant_id);
    assert_eq!(
        service
            .authorize_dispatch(&action, DeviceOperation::Read, "status/battery", 260)
            .await,
        Err(DeviceRefusalReason::ReplayDetected)
    );

    // 6. Expired grant is rejected.
    assert_eq!(
        service
            .authorize_dispatch(
                &sample_action(&paired_a.device_id, paired_a.generation, agent_a.clone()),
                DeviceOperation::Read,
                "status/battery",
                2_500,
            )
            .await,
        Err(DeviceRefusalReason::GrantExpired)
    );

    // 7. Observation becomes stale upon revocation / generation bump.
    let observation = DeviceObservation::new(
        paired_a.device_id.clone(),
        paired_a.generation,
        "status.read",
        250,
        1_000,
        "adapter:ssh",
        serde_json::json!({"battery": 88}),
    )
    .expect("observation");
    assert!(observation.is_fresh(&paired_a, 500));
    assert!(!observation.is_fresh(&paired_a, 1_500));

    let revoked = service
        .revoke_device(&paired_a.device_id, "user_revoked", "user", 300)
        .await
        .expect("revoked");
    assert!(!observation.is_fresh(&revoked, 350));
    assert_eq!(
        service
            .authorize_dispatch(
                &sample_action(&paired_a.device_id, revoked.generation, agent_a),
                DeviceOperation::Read,
                "status/battery",
                350,
            )
            .await,
        Err(DeviceRefusalReason::DeviceRevoked)
    );
}

#[tokio::test]
async fn hard_policy_deny_emergency_stop_rollback_and_ack_not_success() {
    let dir = tempfile::tempdir().expect("tempdir");
    let db_path = dir.path().join("events.db");
    let journal = EventJournal::open(&db_path).expect("journal");
    let permissions = PermissionEngine::new();
    let service = DeviceHubService::new(journal, permissions.clone());

    let device = service
        .add_device(
            &NewDeviceInput {
                device_id: None,
                display_name: "Workshop Controller".into(),
                transport: DeviceTransport::UsbSerial,
                endpoint: "usb:0403:6001".into(),
                capabilities: vec!["status.read".into()],
            },
            "user",
            100,
        )
        .await
        .unwrap();
    service
        .begin_pairing(&device.device_id, &fp('9'), "user", 110)
        .await
        .unwrap();
    let paired = service
        .confirm_pairing(&device.device_id, &fp('9'), None, true, "user", 120)
        .await
        .unwrap();
    let owner = DevicePrincipal {
        kind: GrantPrincipalKind::User,
        id: "owner".into(),
    };
    service
        .issue_grant(
            &NewGrantInput {
                grant_id: None,
                device_id: paired.device_id.clone(),
                operation: DeviceOperation::Read,
                scope: "status".into(),
                principal_kind: GrantPrincipalKind::User,
                principal_id: "owner".into(),
                parent_grant_id: None,
                max_calls: 5,
                expires_at_ms: 100_000,
            },
            "user",
            130,
        )
        .await
        .unwrap();

    // Hard deny policy rule overrides the grant.
    let subject = canonical_device_subject(&paired.device_id, DeviceOperation::Read, "status")
        .expect("subject");
    permissions
        .set_policy_rules(PolicyRuleSet::new(vec![PolicyRule {
            permission: Permission::DeviceRead,
            pattern: subject,
            mode: PermissionMode::Deny,
        }]))
        .await;
    assert_eq!(
        service
            .authorize_dispatch(
                &sample_action(&paired.device_id, paired.generation, owner.clone()),
                DeviceOperation::Read,
                "status",
                140,
            )
            .await,
        Err(DeviceRefusalReason::PermissionDenied)
    );
    permissions
        .set_policy_rules(PolicyRuleSet::new(vec![]))
        .await;

    // Emergency stop persists across restart and blocks dispatch.
    service
        .set_emergency_stop(true, "user_stop", "user", 150)
        .await
        .unwrap();
    let reopened = DeviceHubService::new(
        EventJournal::open(db_path).expect("reopen"),
        PermissionEngine::new(),
    );
    assert!(reopened.settings().await.unwrap().emergency_stop);
    assert_eq!(
        reopened
            .authorize_dispatch(
                &sample_action(&paired.device_id, paired.generation, owner.clone()),
                DeviceOperation::Read,
                "status",
                160,
            )
            .await,
        Err(DeviceRefusalReason::EmergencyStopActive)
    );

    // Clearing emergency stop and engaging rollback execution_enabled=false still blocks without losing evidence.
    reopened
        .set_emergency_stop(false, "resumed", "user", 170)
        .await
        .unwrap();
    reopened
        .set_execution_enabled(false, "rollback_disable", "user", 180)
        .await
        .unwrap();
    assert_eq!(
        reopened
            .authorize_dispatch(
                &sample_action(&paired.device_id, paired.generation, owner),
                DeviceOperation::Read,
                "status",
                190,
            )
            .await,
        Err(DeviceRefusalReason::ExecutionDisabled)
    );
    let journal_entries = reopened.list_journal(None, 50).await.unwrap();
    assert!(!journal_entries.is_empty());

    // Ack-only effect is never confirmed success.
    let ack = DeviceEffect::Confirmed {
        verified_hash: fp('a'),
        ack_only: true,
    };
    let verified = DeviceEffect::Confirmed {
        verified_hash: fp('a'),
        ack_only: false,
    };
    assert!(!ack.is_confirmed_success());
    assert!(verified.is_confirmed_success());
}

#[tokio::test]
async fn approval_ref_is_enforced_when_permission_mode_is_ask() {
    let dir = tempfile::tempdir().expect("tempdir");
    let journal = EventJournal::open(dir.path().join("events.db")).expect("journal");
    let permissions = PermissionEngine::new();
    let service = DeviceHubService::new(journal, permissions.clone());

    let device = service
        .add_device(
            &NewDeviceInput {
                device_id: None,
                display_name: "Relay Box".into(),
                transport: DeviceTransport::Lan,
                endpoint: "192.168.10.2:7443".into(),
                capabilities: vec!["relay.toggle".into()],
            },
            "user",
            100,
        )
        .await
        .unwrap();
    service
        .begin_pairing(&device.device_id, &fp('7'), "user", 110)
        .await
        .unwrap();
    let paired = service
        .confirm_pairing(&device.device_id, &fp('7'), None, true, "user", 120)
        .await
        .unwrap();
    let owner = DevicePrincipal {
        kind: GrantPrincipalKind::User,
        id: "owner".into(),
    };
    service
        .issue_grant(
            &NewGrantInput {
                grant_id: None,
                device_id: paired.device_id.clone(),
                operation: DeviceOperation::Physical,
                scope: "gpio:relay1".into(),
                principal_kind: GrantPrincipalKind::User,
                principal_id: "owner".into(),
                parent_grant_id: None,
                max_calls: 3,
                expires_at_ms: 100_000,
            },
            "user",
            130,
        )
        .await
        .unwrap();

    // Override the canonical device path to Ask so an explicit approval token is required.
    let subject =
        canonical_device_subject(&paired.device_id, DeviceOperation::Physical, "gpio:relay1")
            .expect("subject");
    permissions
        .set_path_grant(
            Permission::DevicePhysical,
            subject.as_str(),
            PermissionMode::Ask,
            None,
            None,
        )
        .await;

    let mut action = sample_action(&paired.device_id, paired.generation, owner);
    action.capability_id = "relay.toggle".into();

    assert_eq!(
        service
            .authorize_dispatch(&action, DeviceOperation::Physical, "gpio:relay1", 200)
            .await,
        Err(DeviceRefusalReason::PermissionNeedsApproval)
    );

    action.approval_ref = Some(Uuid::new_v4());
    assert_eq!(
        service
            .authorize_dispatch(&action, DeviceOperation::Physical, "gpio:relay1", 210)
            .await,
        Err(DeviceRefusalReason::ApprovalRefMissingOrMismatch)
    );

    let approval = permissions
        .create_approval_scoped_for_call(
            action.task_id,
            action.session_id,
            &action.capability_id,
            Permission::DevicePhysical,
            &subject,
            &action.args,
        )
        .await;
    permissions.resolve(approval.id, true).await;
    action.approval_ref = Some(approval.id);

    let ticket = service
        .authorize_dispatch(&action, DeviceOperation::Physical, "gpio:relay1", 220)
        .await
        .expect("approved physical dispatch succeeds");
    assert_eq!(ticket.operation, DeviceOperation::Physical);

    // One-shot approval cannot be reused with a new idempotency key.
    action.idempotency_key = format!("fresh-{}", Uuid::new_v4());
    assert_eq!(
        service
            .authorize_dispatch(&action, DeviceOperation::Physical, "gpio:relay1", 230)
            .await,
        Err(DeviceRefusalReason::ApprovalRefMissingOrMismatch)
    );
}

#[tokio::test]
async fn identity_rotation_invalidates_grants_and_discovery_candidates_cannot_be_dispatched() {
    let dir = tempfile::tempdir().expect("tempdir");
    let journal = EventJournal::open(dir.path().join("events.db")).expect("journal");
    let service = DeviceHubService::new(journal, PermissionEngine::new());

    let candidate_id = Uuid::new_v4().to_string();
    service
        .record_discovery_candidate(
            &DiscoveryCandidateRecord {
                candidate_id: candidate_id.clone(),
                display_name: "Unpaired Hub".into(),
                transport: DeviceTransport::Lan,
                endpoint: "192.168.1.77:7443".into(),
                advertised_fingerprint: Some(fp('5')),
                provenance: "mdns".into(),
                discovered_at_ms: 100,
                expires_at_ms: 5_000,
                schema_version: DEVICE_HUB_SCHEMA_VERSION,
            },
            100,
        )
        .await
        .unwrap();
    assert_eq!(
        service.list_discovery_candidates(200).await.unwrap().len(),
        1
    );
    assert!(service.list_devices().await.unwrap().is_empty());

    let owner = DevicePrincipal {
        kind: GrantPrincipalKind::User,
        id: "owner".into(),
    };
    assert_eq!(
        service
            .authorize_dispatch(
                &sample_action(&candidate_id, 1, owner.clone()),
                DeviceOperation::Read,
                "status",
                250,
            )
            .await,
        Err(DeviceRefusalReason::DeviceNotFound)
    );

    let device = service
        .add_device(
            &NewDeviceInput {
                device_id: None,
                display_name: "Pi Node".into(),
                transport: DeviceTransport::Ssh,
                endpoint: "192.168.1.78:22".into(),
                capabilities: vec!["status.read".into()],
            },
            "user",
            300,
        )
        .await
        .unwrap();
    service
        .begin_pairing(&device.device_id, &fp('a'), "user", 310)
        .await
        .unwrap();
    let paired = service
        .confirm_pairing(&device.device_id, &fp('a'), None, true, "user", 320)
        .await
        .unwrap();
    service
        .issue_grant(
            &NewGrantInput {
                grant_id: None,
                device_id: paired.device_id.clone(),
                operation: DeviceOperation::Read,
                scope: "status".into(),
                principal_kind: GrantPrincipalKind::User,
                principal_id: "owner".into(),
                parent_grant_id: None,
                max_calls: 3,
                expires_at_ms: 50_000,
            },
            "user",
            330,
        )
        .await
        .unwrap();

    // Rotate identity: forces re-verification and revokes old grants.
    let rotated = service
        .rotate_device_identity(&paired.device_id, &fp('b'), "user", 340)
        .await
        .unwrap();
    assert_eq!(rotated.trust_state, TrustState::PairingPending);
    assert_eq!(rotated.generation, paired.generation + 1);
    assert_eq!(
        service
            .authorize_dispatch(
                &sample_action(&paired.device_id, rotated.generation, owner),
                DeviceOperation::Read,
                "status",
                350,
            )
            .await,
        Err(DeviceRefusalReason::DeviceNotPaired)
    );
}
