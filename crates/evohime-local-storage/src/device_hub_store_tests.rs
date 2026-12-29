use super::*;

fn open_in_memory() -> Connection {
    let connection = Connection::open_in_memory().expect("in-memory sqlite");
    connection
        .pragma_update(None, "foreign_keys", true)
        .expect("foreign keys");
    install_schema(&connection).expect("device hub schema");
    connection
}

fn fp(ch: char) -> String {
    ch.to_string().repeat(64)
}

// Seed synthetic state for bookkeeping tests only. No production trust
// promotion is permitted without a live authenticated target verifier.
fn seed_trust_fixture(
    connection: &Connection,
    device_id: &str,
    fingerprint: &str,
    secret_ref: Option<&str>,
    now_ms: i64,
) -> RegisteredDeviceRecord {
    let before = get_device(connection, device_id).unwrap().unwrap();
    assert_eq!(before.trust_state, TrustState::PairingPending);
    assert!(matches!(
        confirm_pairing(connection, device_id, fingerprint, secret_ref, true, "user", now_ms),
        Err(DeviceHubStoreError::Conflict(ref code)) if code == "authenticated_pairing_unavailable"
    ));
    assert_eq!(get_device(connection, device_id).unwrap().unwrap(), before);
    assert_eq!(
        connection
            .execute(
                "UPDATE device_hub_devices SET trust_state='trusted', secret_ref=?2,
         generation=generation+1, last_seen_ms=?3, updated_at_ms=?3
         WHERE device_id=?1 AND trust_state='pairing_pending' AND identity_fingerprint=?4",
                params![device_id, secret_ref, now_ms, fingerprint],
            )
            .unwrap(),
        1
    );
    connection.execute(
        "INSERT INTO device_hub_settings(singleton_id,emergency_stop,execution_enabled,updated_at_ms)
         VALUES(1,0,1,?1) ON CONFLICT(singleton_id) DO UPDATE SET execution_enabled=1",
        [now_ms],
    ).unwrap();
    get_device(connection, device_id).unwrap().unwrap()
}

#[test]
fn add_list_rename_revoke_and_remove_preserve_invariants_and_evidence() {
    let conn = open_in_memory();
    let added = add_device(
        &conn,
        &NewDeviceInput {
            device_id: None,
            display_name: "Home Lab PC".into(),
            transport: DeviceTransport::Lan,
            endpoint: "192.168.1.42:7443".into(),
            capabilities: vec!["status.read".into(), "service.restart".into()],
        },
        "user",
        1_000,
    )
    .expect("device added");
    assert!(is_valid_uuid(&added.device_id));
    assert_eq!(added.trust_state, TrustState::Unpaired);
    assert_eq!(added.connection_state, ConnectionState::Disconnected);
    assert_eq!(added.generation, 1);
    assert!(added.identity_fingerprint.is_none());
    assert!(added.secret_ref.is_none());

    let renamed =
        rename_device(&conn, &added.device_id, "Desk Workstation", "user", 1_100).expect("renamed");
    assert_eq!(renamed.device_id, added.device_id);
    assert_eq!(renamed.display_name, "Desk Workstation");
    assert_eq!(renamed.trust_state, TrustState::Unpaired);
    assert_eq!(renamed.generation, 1);

    let pending =
        begin_pairing(&conn, &added.device_id, &fp('a'), "user", 1_200).expect("pairing started");
    assert_eq!(pending.trust_state, TrustState::PairingPending);
    assert_eq!(pending.generation, 2);

    // Confirming without target confirmation or mismatched fingerprint must fail.
    assert!(confirm_pairing(
        &conn,
        &added.device_id,
        &fp('a'),
        Some("keystore:evohime.device.1"),
        false,
        "user",
        1_300
    )
    .is_err());
    assert!(confirm_pairing(
        &conn,
        &added.device_id,
        &fp('b'),
        Some("keystore:evohime.device.1"),
        true,
        "user",
        1_300
    )
    .is_err());

    let trusted = seed_trust_fixture(
        &conn,
        &added.device_id,
        &fp('a'),
        Some("keystore:evohime.device.1"),
        1_400,
    );
    assert_eq!(trusted.trust_state, TrustState::Trusted);
    assert_eq!(trusted.generation, 3);
    assert_eq!(
        trusted.secret_ref.as_deref(),
        Some("keystore:evohime.device.1")
    );

    let grant = issue_grant(
        &conn,
        &NewGrantInput {
            grant_id: None,
            device_id: added.device_id.clone(),
            operation: DeviceOperation::Read,
            scope: "status".into(),
            principal_kind: GrantPrincipalKind::User,
            principal_id: "owner".into(),
            parent_grant_id: None,
            max_calls: 5,
            expires_at_ms: 10_000,
        },
        "user",
        1_500,
    )
    .expect("grant issued");
    assert_eq!(grant.device_generation, 3);
    assert_eq!(
        count_active_grants(&conn, &added.device_id, 3, 1_600).expect("count"),
        1
    );

    let revoked =
        revoke_device(&conn, &added.device_id, "user_revoked", "user", 2_000).expect("revoked");
    assert_eq!(revoked.trust_state, TrustState::Revoked);
    assert_eq!(revoked.connection_state, ConnectionState::Disconnected);
    assert_eq!(revoked.generation, 4);
    assert!(revoked.secret_ref.is_none());
    let stored_grant = get_grant(&conn, &grant.grant_id)
        .expect("read grant")
        .expect("grant exists");
    assert!(stored_grant.revoked);

    remove_device(&conn, &added.device_id, "user_removed", "user", 2_100).expect("removed");
    assert!(get_device(&conn, &added.device_id)
        .expect("lookup")
        .is_none());
    assert!(list_devices(&conn).expect("list").is_empty());

    // Bounded journal retains redacted evidence even after removal.
    let journal = list_journal_entries(&conn, Some(&added.device_id), 20).expect("journal");
    assert!(journal
        .iter()
        .any(|entry| entry.event_kind == "device.removed"));
    assert!(journal
        .iter()
        .any(|entry| entry.event_kind == "device.revoked"));
    for entry in &journal {
        assert!(!entry
            .redacted_summary_json
            .contains("keystore:evohime.device.1"));
        assert!(!entry.redacted_summary_json.contains("192.168.1.42"));
    }
}

#[test]
fn rejects_raw_secrets_malformed_inputs_and_widening_delegation() {
    let conn = open_in_memory();
    assert!(add_device(
        &conn,
        &NewDeviceInput {
            device_id: Some("not-a-uuid".into()),
            display_name: "Valid".into(),
            transport: DeviceTransport::Lan,
            endpoint: "10.0.0.1:443".into(),
            capabilities: vec![],
        },
        "user",
        10,
    )
    .is_err());
    assert!(add_device(
        &conn,
        &NewDeviceInput {
            device_id: None,
            display_name: "Bad\nName".into(),
            transport: DeviceTransport::Lan,
            endpoint: "10.0.0.1:443".into(),
            capabilities: vec![],
        },
        "user",
        10,
    )
    .is_err());
    assert!(add_device(
        &conn,
        &NewDeviceInput {
            device_id: None,
            display_name: "Valid".into(),
            transport: DeviceTransport::Lan,
            endpoint: "10.0.0.1 443".into(),
            capabilities: vec![],
        },
        "user",
        10,
    )
    .is_err());

    let device = add_device(
        &conn,
        &NewDeviceInput {
            device_id: None,
            display_name: "Sensor".into(),
            transport: DeviceTransport::UsbSerial,
            endpoint: "usb:1234:5678".into(),
            capabilities: vec!["sensor.read".into()],
        },
        "user",
        10,
    )
    .expect("device added");

    // Unpaired device cannot receive a grant.
    assert!(issue_grant(
        &conn,
        &NewGrantInput {
            grant_id: None,
            device_id: device.device_id.clone(),
            operation: DeviceOperation::Read,
            scope: "sensor".into(),
            principal_kind: GrantPrincipalKind::User,
            principal_id: "owner".into(),
            parent_grant_id: None,
            max_calls: 2,
            expires_at_ms: 1_000,
        },
        "user",
        20,
    )
    .is_err());

    begin_pairing(&conn, &device.device_id, &fp('c'), "user", 30).expect("begin");
    // Raw key material must be rejected as secret_ref.
    for forbidden in [
        "sk-live-secret-123456",
        "-----BEGIN PRIVATE KEY-----",
        "keystore:password=123",
        "raw-token-without-prefix",
    ] {
        assert!(
            confirm_pairing(
                &conn,
                &device.device_id,
                &fp('c'),
                Some(forbidden),
                true,
                "user",
                40,
            )
            .is_err(),
            "{forbidden} must be rejected"
        );
    }

    seed_trust_fixture(
        &conn,
        &device.device_id,
        &fp('c'),
        Some("keystore:evohime.device.sensor"),
        40,
    );

    let parent = issue_grant(
        &conn,
        &NewGrantInput {
            grant_id: None,
            device_id: device.device_id.clone(),
            operation: DeviceOperation::Read,
            scope: "sensor/temp".into(),
            principal_kind: GrantPrincipalKind::Session,
            principal_id: "session-1".into(),
            parent_grant_id: None,
            max_calls: 3,
            expires_at_ms: 5_000,
        },
        "user",
        50,
    )
    .expect("parent grant");

    // Widening scope, expiry, budget, or operation must be rejected.
    assert!(issue_grant(
        &conn,
        &NewGrantInput {
            grant_id: None,
            device_id: device.device_id.clone(),
            operation: DeviceOperation::Read,
            scope: "sensor".into(),
            principal_kind: GrantPrincipalKind::HiveAgent,
            principal_id: "agent-1".into(),
            parent_grant_id: Some(parent.grant_id.clone()),
            max_calls: 1,
            expires_at_ms: 4_000,
        },
        "hive",
        60,
    )
    .is_err());
    assert!(issue_grant(
        &conn,
        &NewGrantInput {
            grant_id: None,
            device_id: device.device_id.clone(),
            operation: DeviceOperation::Read,
            scope: "sensor/temp/room1".into(),
            principal_kind: GrantPrincipalKind::HiveAgent,
            principal_id: "agent-1".into(),
            parent_grant_id: Some(parent.grant_id.clone()),
            max_calls: 4,
            expires_at_ms: 4_000,
        },
        "hive",
        60,
    )
    .is_err());
    assert!(issue_grant(
        &conn,
        &NewGrantInput {
            grant_id: None,
            device_id: device.device_id.clone(),
            operation: DeviceOperation::Read,
            scope: "sensor/temp/room1".into(),
            principal_kind: GrantPrincipalKind::HiveAgent,
            principal_id: "agent-1".into(),
            parent_grant_id: Some(parent.grant_id.clone()),
            max_calls: 2,
            expires_at_ms: 6_000,
        },
        "hive",
        60,
    )
    .is_err());

    let child = issue_grant(
        &conn,
        &NewGrantInput {
            grant_id: None,
            device_id: device.device_id.clone(),
            operation: DeviceOperation::Read,
            scope: "sensor/temp/room1".into(),
            principal_kind: GrantPrincipalKind::HiveAgent,
            principal_id: "agent-1".into(),
            parent_grant_id: Some(parent.grant_id.clone()),
            max_calls: 2,
            expires_at_ms: 4_000,
        },
        "hive",
        60,
    )
    .expect("narrowed delegation succeeds");
    assert_eq!(
        child.parent_grant_id.as_deref(),
        Some(parent.grant_id.as_str())
    );

    // Revoking parent cascades to child grant.
    let revoked_count = revoke_grant(&conn, &parent.grant_id, "parent_revoked", "user", 70)
        .expect("cascade revoke");
    assert_eq!(revoked_count, 2);
    assert!(get_grant(&conn, &child.grant_id).unwrap().unwrap().revoked);
}

#[test]
fn discovery_candidates_are_separated_and_idempotency_blocks_replay() {
    let conn = open_in_memory();
    let candidate_id = Uuid::now_v7().to_string();
    let saved = upsert_discovery_candidate(
        &conn,
        &DiscoveryCandidateRecord {
            candidate_id: candidate_id.clone(),
            display_name: "Nearby Printer".into(),
            transport: DeviceTransport::Lan,
            endpoint: "192.168.1.99:631".into(),
            advertised_fingerprint: Some(fp('d')),
            provenance: "mdns".into(),
            discovered_at_ms: 100,
            expires_at_ms: 500,
            schema_version: DEVICE_HUB_SCHEMA_VERSION,
        },
        100,
    )
    .expect("candidate stored");
    assert_eq!(saved.candidate_id, candidate_id);
    assert!(list_devices(&conn).expect("devices").is_empty());
    assert_eq!(
        list_discovery_candidates(&conn, 200)
            .expect("candidates")
            .len(),
        1
    );
    assert!(list_discovery_candidates(&conn, 600)
        .expect("expired")
        .is_empty());

    let device = add_device(
        &conn,
        &NewDeviceInput {
            device_id: None,
            display_name: "Box".into(),
            transport: DeviceTransport::Ssh,
            endpoint: "10.0.0.5:22".into(),
            capabilities: vec!["status.read".into()],
        },
        "user",
        100,
    )
    .expect("device");
    begin_pairing(&conn, &device.device_id, &fp('e'), "user", 110).expect("begin");
    let paired = seed_trust_fixture(&conn, &device.device_id, &fp('e'), None, 120);
    let grant = issue_grant(
        &conn,
        &NewGrantInput {
            grant_id: None,
            device_id: paired.device_id.clone(),
            operation: DeviceOperation::Read,
            scope: "status".into(),
            principal_kind: GrantPrincipalKind::User,
            principal_id: "owner".into(),
            parent_grant_id: None,
            max_calls: 2,
            expires_at_ms: 1_000,
        },
        "user",
        130,
    )
    .expect("grant");

    let consumed = consume_grant_and_record_idempotency(
        &conn,
        &grant.grant_id,
        &paired.device_id,
        paired.generation,
        &fp('e'),
        "idem-key-1",
        &fp('f'),
        "unavailable",
        "user",
        140,
    )
    .expect("first consume");
    assert_eq!(consumed.used_calls, 1);

    // Replaying the exact idempotency key fails without consuming budget.
    assert!(consume_grant_and_record_idempotency(
        &conn,
        &grant.grant_id,
        &paired.device_id,
        paired.generation,
        &fp('e'),
        "idem-key-1",
        &fp('f'),
        "unavailable",
        "user",
        150,
    )
    .is_err());
    assert_eq!(
        get_grant(&conn, &grant.grant_id)
            .unwrap()
            .unwrap()
            .used_calls,
        1
    );
}

#[test]
fn registry_only_refuses_unverified_activation_and_credential_endpoints() {
    let conn = open_in_memory();
    assert!(!get_settings(&conn).unwrap().execution_enabled);
    assert!(matches!(
        set_execution_enabled(&conn, true, "user_enable", "user", 10),
        Err(DeviceHubStoreError::Conflict(ref code)) if code == "authenticated_adapter_unavailable"
    ));
    for endpoint in [
        "https://user:password@host",
        "https://host?token=secret",
        "https://host#secret",
    ] {
        assert!(normalize_endpoint(endpoint).is_err());
    }
    let device = add_device(
        &conn,
        &NewDeviceInput {
            device_id: None,
            display_name: "Registry only".into(),
            transport: DeviceTransport::Lan,
            endpoint: "10.0.0.1:443".into(),
            capabilities: vec!["status.read".into()],
        },
        "user",
        20,
    )
    .unwrap();
    assert!(matches!(
        update_connection_state(&conn, &device.device_id, ConnectionState::Connected, Some(21), 21),
        Err(DeviceHubStoreError::Conflict(ref code)) if code == "authenticated_adapter_unavailable"
    ));
    let pending = begin_pairing(&conn, &device.device_id, &fp('a'), "user", 30).unwrap();
    assert!(matches!(
        confirm_pairing(&conn, &device.device_id, &fp('a'), None, true, "user", 40),
        Err(DeviceHubStoreError::Conflict(ref code)) if code == "authenticated_pairing_unavailable"
    ));
    assert_eq!(
        get_device(&conn, &device.device_id).unwrap().unwrap(),
        pending
    );
    assert!(!get_settings(&conn).unwrap().execution_enabled);
}

#[test]
fn shared_ancestor_budget_and_stop_are_atomic_and_replay_keys_are_not_evicted() {
    let conn = open_in_memory();
    let added = add_device(
        &conn,
        &NewDeviceInput {
            device_id: None,
            display_name: "Synthetic policy fixture".into(),
            transport: DeviceTransport::Lan,
            endpoint: "10.0.0.1:443".into(),
            capabilities: vec!["status.read".into()],
        },
        "user",
        20,
    )
    .unwrap();
    begin_pairing(&conn, &added.device_id, &fp('b'), "user", 30).unwrap();
    let device = seed_trust_fixture(&conn, &added.device_id, &fp('b'), None, 40);
    let make_grant = |principal: &str, parent: Option<String>| {
        issue_grant(
            &conn,
            &NewGrantInput {
                grant_id: None,
                device_id: device.device_id.clone(),
                operation: DeviceOperation::Read,
                scope: "status".into(),
                principal_kind: GrantPrincipalKind::HiveAgent,
                principal_id: principal.into(),
                parent_grant_id: parent,
                max_calls: 2,
                expires_at_ms: 10_000,
            },
            "user",
            50,
        )
        .unwrap()
    };
    let parent = make_grant("root", None);
    let one = make_grant("child-one", Some(parent.grant_id.clone()));
    let two = make_grant("child-two", Some(parent.grant_id.clone()));
    let consume = |grant_id: &str, key: &str| {
        consume_grant_and_record_idempotency(
            &conn,
            grant_id,
            &device.device_id,
            device.generation,
            &fp('b'),
            key,
            &fp('c'),
            "unavailable",
            "user",
            60,
        )
    };
    let used = |grant_id: &str| get_grant(&conn, grant_id).unwrap().unwrap().used_calls;

    set_emergency_stop(&conn, true, "user_stop", "user", 55).unwrap();
    assert!(matches!(consume(&one.grant_id, "stopped"),
        Err(DeviceHubStoreError::Conflict(ref code)) if code == "execution_blocked"));
    assert_eq!(used(&parent.grant_id), 0);
    assert!(get_idempotency_record(&conn, &device.device_id, "stopped")
        .unwrap()
        .is_none());
    set_emergency_stop(&conn, false, "user_resume", "user", 56).unwrap();
    consume(&one.grant_id, "one").unwrap();
    consume(&two.grant_id, "two").unwrap();
    assert_eq!(used(&parent.grant_id), 2);
    assert_eq!(used(&one.grant_id), 1);
    assert_eq!(used(&two.grant_id), 1);
    assert!(consume(&one.grant_id, "over-budget").is_err());
    assert_eq!(used(&one.grant_id), 1);
    assert!(
        get_idempotency_record(&conn, &device.device_id, "over-budget")
            .unwrap()
            .is_none()
    );

    // Fill the bounded replay ledger with synthetic rows; preserve existing
    // old keys instead of silently evicting them to admit another operation.
    let independent = make_grant("independent", None);
    conn.execute(
        "WITH RECURSIVE seq(n) AS (SELECT 1 UNION ALL SELECT n+1 FROM seq WHERE n<?1)
         INSERT INTO device_hub_idempotency(device_id,idempotency_key,action_hash,effect_status,recorded_at_ms)
         SELECT ?2,'fixture-'||n,?3,'unavailable',61 FROM seq",
        params![(MAX_IDEMPOTENCY_ENTRIES-2) as i64,device.device_id,fp('c')],
    ).unwrap();
    assert!(matches!(consume(&independent.grant_id, "new-key"),
        Err(DeviceHubStoreError::CapacityExceeded(ref code)) if code == "idempotency_limit_reached"));
    assert!(matches!(consume(&independent.grant_id, "one"),
        Err(DeviceHubStoreError::Conflict(ref code)) if code == "replay_detected"));
    assert_eq!(used(&independent.grant_id), 0);
    assert!(get_idempotency_record(&conn, &device.device_id, "one")
        .unwrap()
        .is_some());
}
