use super::*;
use evohime_permissions::{PolicyRule, PolicyRuleSet};
use std::sync::atomic::{AtomicUsize, Ordering};

fn fp(ch: char) -> String {
    ch.to_string().repeat(64)
}

// Synthetic trusted-row fixture for testing storage/policy mechanics only.
// Production caller confirmation must fail even with a matching fingerprint.
async fn seed_trust_fixture(
    service: &DeviceHubService,
    device_id: &str,
    fingerprint: &str,
    secret_ref: Option<&str>,
    now_ms: i64,
) -> RegisteredDeviceRecord {
    let before = service.get_device(device_id).await.unwrap().unwrap();
    assert_eq!(before.trust_state, TrustState::PairingPending);
    assert!(matches!(
        service.confirm_pairing(device_id, fingerprint, secret_ref, true, "user", now_ms).await,
        Err(DeviceHubStoreError::Conflict(ref code)) if code == "authenticated_pairing_unavailable"
    ));
    assert_eq!(
        service.get_device(device_id).await.unwrap().unwrap(),
        before
    );
    {
        let database = service.journal.database().lock().await;
        let conn = database.connection();
        assert_eq!(
            conn.execute(
                "UPDATE device_hub_devices SET trust_state='trusted', secret_ref=?2,
             generation=generation+1, last_seen_ms=?3, updated_at_ms=?3
             WHERE device_id=?1 AND trust_state='pairing_pending' AND identity_fingerprint=?4",
                rusqlite::params![device_id, secret_ref, now_ms, fingerprint],
            )
            .unwrap(),
            1
        );
        conn.execute(
            "INSERT INTO device_hub_settings(singleton_id,emergency_stop,execution_enabled,updated_at_ms)
             VALUES(1,0,1,?1) ON CONFLICT(singleton_id) DO UPDATE SET execution_enabled=1",
            [now_ms],
        ).unwrap();
    }
    service.get_device(device_id).await.unwrap().unwrap()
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
                reason_code: DeviceRefusalReason::ExecutionDisabled
            }
        );
        assert_eq!(calls.load(Ordering::SeqCst), 0);

        // Seed an explicitly synthetic trusted row for policy bookkeeping.
        service
            .begin_pairing(&trusted_id, &fp('a'), "user", 1_100)
            .await
            .expect("begin pairing");
        let paired = seed_trust_fixture(
            &service,
            &trusted_id,
            &fp('a'),
            Some("keystore:evohime.device.office"),
            1_200,
        )
        .await;
        service
            .fixture_issue_grant(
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
                reason_code: DeviceRefusalReason::AuthenticatedAdapterUnavailable
            }
        );
        assert_eq!(calls.load(Ordering::SeqCst), 0);
        assert_eq!(
            service
                .fixture_authorize_policy(
                    &sample_action(&unpaired_id, 1, owner.clone()),
                    DeviceOperation::Read,
                    "status",
                    1_500
                )
                .await,
            Err(DeviceRefusalReason::DeviceNotPaired)
        );

        // Renaming the synthetic trusted row keeps its trust & grants intact.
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
        // Unverified historical metadata persists, but UI must not claim
        // real trust, connectivity, a usable secret, or executable grants.
        assert_eq!(trusted_view.trust_state, TrustState::PairingPending);
        assert_eq!(trusted_view.active_grant_count, 0);
        assert!(!trusted_view.commands_allowed);
        assert!(!trusted_view.has_secret_ref);
        assert!(!snapshot.execution_enabled);
        let raw = service.get_device(&trusted_id).await.unwrap().unwrap();
        assert_eq!(raw.trust_state, TrustState::Trusted);
        assert!(raw.secret_ref.is_some());
        assert_eq!(
            service
                .list_grants_for_device(&trusted_id)
                .await
                .unwrap()
                .len(),
            1
        );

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
            .fixture_authorize_policy(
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

        // Only the fixture policy helper may exercise synthetic grants.
        let synced = service
            .fixture_sync_active_grants_to_permissions(2_200)
            .await
            .expect("sync");
        assert_eq!(synced, 1);
        let ticket = service
            .fixture_authorize_policy(
                &sample_action(&trusted_id, trusted_view.generation, owner),
                DeviceOperation::Read,
                "status",
                2_300,
            )
            .await
            .expect("authorized after restart sync");
        assert_eq!(ticket.device_id, trusted_id);
        assert_eq!(ticket.device_generation, trusted_view.generation);

        // Even a synthetic trusted record and permission path grant do not
        // make the public production gate or callback usable.
        let action = sample_action(
            &trusted_id,
            raw.generation,
            DevicePrincipal {
                kind: GrantPrincipalKind::User,
                id: "owner".into(),
            },
        );
        let calls = AtomicUsize::new(0);
        let before = service.list_grants_for_device(&trusted_id).await.unwrap();
        assert_eq!(
            service
                .authorize_dispatch(&action, DeviceOperation::Read, "status", 2_400)
                .await,
            Err(DeviceRefusalReason::AuthenticatedAdapterUnavailable)
        );
        let effect = service
            .dispatch_with_adapter(&action, DeviceOperation::Read, "status", 2_400, |_| {
                calls.fetch_add(1, Ordering::SeqCst);
                DeviceEffect::Confirmed {
                    verified_hash: fp('a'),
                    ack_only: false,
                }
            })
            .await;
        assert_eq!(
            effect,
            DeviceEffect::Refused {
                reason_code: DeviceRefusalReason::AuthenticatedAdapterUnavailable
            }
        );
        assert_eq!(calls.load(Ordering::SeqCst), 0);
        assert_eq!(
            service.list_grants_for_device(&trusted_id).await.unwrap(),
            before
        );
        assert!(service
            .journal
            .device_hub_get_idempotency_record(&trusted_id, &action.idempotency_key)
            .await
            .unwrap()
            .is_none());
        assert!(service
            .sync_active_grants_to_permissions(2_400)
            .await
            .is_err());
        assert!(service
            .set_execution_enabled(true, "user_enable", "user", 2_400)
            .await
            .is_err());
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
    let paired_a = seed_trust_fixture(&service, &dev_a.device_id, &fp('1'), None, 120).await;

    service
        .begin_pairing(&dev_b.device_id, &fp('2'), "user", 110)
        .await
        .unwrap();
    let paired_b = seed_trust_fixture(&service, &dev_b.device_id, &fp('2'), None, 120).await;

    let agent_a = DevicePrincipal {
        kind: GrantPrincipalKind::HiveAgent,
        id: "agent-alpha".into(),
    };
    let agent_b = DevicePrincipal {
        kind: GrantPrincipalKind::HiveAgent,
        id: "agent-beta".into(),
    };

    let parent = service
        .fixture_issue_grant(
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
        .fixture_delegate_grant(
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
            .fixture_authorize_policy(&write_action, DeviceOperation::Write, "status/battery", 200)
            .await,
        Err(DeviceRefusalReason::GrantMissingOrInvalid)
    );
    assert_eq!(
        service
            .fixture_authorize_policy(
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
            .fixture_authorize_policy(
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
            .fixture_authorize_policy(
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
            .fixture_authorize_policy(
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
        .fixture_authorize_policy(&action, DeviceOperation::Read, "status/battery", 250)
        .await
        .expect("valid delegated dispatch");
    assert_eq!(ticket.grant_id, delegated.grant_id);
    assert_eq!(
        service
            .fixture_authorize_policy(&action, DeviceOperation::Read, "status/battery", 260)
            .await,
        Err(DeviceRefusalReason::ReplayDetected)
    );

    // 6. Expired grant is rejected.
    assert_eq!(
        service
            .fixture_authorize_policy(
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
            .fixture_authorize_policy(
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
    let paired = seed_trust_fixture(&service, &device.device_id, &fp('9'), None, 120).await;
    let owner = DevicePrincipal {
        kind: GrantPrincipalKind::User,
        id: "owner".into(),
    };
    service
        .fixture_issue_grant(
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
            .fixture_authorize_policy(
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
            .fixture_authorize_policy(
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
            .fixture_authorize_policy(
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
    let paired = seed_trust_fixture(&service, &device.device_id, &fp('7'), None, 120).await;
    let owner = DevicePrincipal {
        kind: GrantPrincipalKind::User,
        id: "owner".into(),
    };
    service
        .fixture_issue_grant(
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
            .fixture_authorize_policy(&action, DeviceOperation::Physical, "gpio:relay1", 200)
            .await,
        Err(DeviceRefusalReason::PermissionNeedsApproval)
    );

    action.approval_ref = Some(Uuid::new_v4());
    assert_eq!(
        service
            .fixture_authorize_policy(&action, DeviceOperation::Physical, "gpio:relay1", 210)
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
        .fixture_authorize_policy(&action, DeviceOperation::Physical, "gpio:relay1", 220)
        .await
        .expect("approved physical dispatch succeeds");
    assert_eq!(ticket.operation, DeviceOperation::Physical);

    // One-shot approval cannot be reused with a new idempotency key.
    action.idempotency_key = format!("fresh-{}", Uuid::new_v4());
    assert_eq!(
        service
            .fixture_authorize_policy(&action, DeviceOperation::Physical, "gpio:relay1", 230)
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
    let candidate_action = sample_action(&candidate_id, 1, owner.clone());
    assert_eq!(
        service
            .fixture_authorize_policy(&candidate_action, DeviceOperation::Read, "status", 240)
            .await,
        Err(DeviceRefusalReason::ExecutionDisabled)
    );
    // Enable only the isolated policy fixture to test the discovery boundary.
    // The production gate remains unavailable even for synthetic trust.
    {
        let database = service.journal.database().lock().await;
        database.connection().execute(
            "INSERT INTO device_hub_settings(singleton_id,emergency_stop,execution_enabled,updated_at_ms)
             VALUES(1,0,1,?1) ON CONFLICT(singleton_id) DO UPDATE SET execution_enabled=1",
            [245],
        ).unwrap();
    }
    assert_eq!(
        service
            .fixture_authorize_policy(&candidate_action, DeviceOperation::Read, "status", 250)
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
    let paired = seed_trust_fixture(&service, &device.device_id, &fp('a'), None, 320).await;
    service
        .fixture_issue_grant(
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
            .fixture_authorize_policy(
                &sample_action(&paired.device_id, rotated.generation, owner),
                DeviceOperation::Read,
                "status",
                350,
            )
            .await,
        Err(DeviceRefusalReason::DeviceNotPaired)
    );
}
