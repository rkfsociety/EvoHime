use super::*;
use crate::{agent_role_profiles_store, persistent_agent_registry_store, LocalDatabase};
use std::sync::{Arc, Barrier};
use std::time::Duration;

struct Fixture {
    membership: SpecialistMembership,
    agent_json: Vec<u8>,
    profile_json: Vec<u8>,
}

fn fixture(
    project: &str,
    id: &str,
    revision: u64,
    profile_revision: u64,
    state: SpecialistState,
) -> Fixture {
    let profile_id = format!("profile-{id}");
    let profile_json = serde_json::to_vec(&serde_json::json!({
        "schema_version": 1,
        "id": profile_id,
        "revision": profile_revision,
        "execution_mode": "ai",
        "objective": "canonical profile instruction fixture",
    }))
    .unwrap();
    let profile = RevisionPin {
        revision: profile_revision,
        hash: sha(&profile_json),
    };
    // These are storage-contract fixtures, not a substitute for Core's
    // canonical PersistentAgent validator.
    let agent = RevisionPin {
        revision,
        hash: sha(format!("{project}:{id}:{revision}:{state:?}").as_bytes()),
    };
    let agent_json = serde_json::to_vec(&serde_json::json!({
        "schema_version": 1,
        "id": id,
        "revision": revision,
        "content_hash": agent.hash,
        "status": state.agent_status(),
        "organization_scope": {"kind":"project","id":project},
        "role_profile_ref": {"id":profile_id,"revision":profile.revision,"content_hash":profile.hash},
    })).unwrap();
    let model_policy_json = r#"{"kind":"inherit"}"#.to_owned();
    let membership = SpecialistMembership {
        project_id: project.to_owned(),
        project_binding_digest: sha(format!("root:{project}").as_bytes()),
        specialist_id: id.to_owned(),
        binding_revision: revision,
        agent,
        profile_id,
        profile,
        role_slug: "graphics".to_owned(),
        priority: 1,
        state,
        model_policy_hash: sha(model_policy_json.as_bytes()),
        model_policy_json,
    };
    Fixture {
        membership,
        agent_json,
        profile_json,
    }
}

fn install(conn: &Connection) {
    agent_role_profiles_store::install_schema(conn).unwrap();
    persistent_agent_registry_store::install_schema(conn).unwrap();
    install_schema(conn).unwrap();
}

fn memory() -> Connection {
    let conn = Connection::open_in_memory().unwrap();
    install(&conn);
    conn
}

fn input<'a>(
    draft: &'a Fixture,
    previous: Option<&'a SpecialistMembership>,
    operation: &'a str,
    new_profile: bool,
) -> SaveSpecialistInput<'a> {
    SaveSpecialistInput {
        operation_id: operation,
        owner_request_hash: None,
        expected_binding_revision: previous.map(|m| m.binding_revision),
        expected_agent: previous.map(|m| &m.agent),
        membership: &draft.membership,
        agent_json: &draft.agent_json,
        profile: if new_profile {
            ProfileWrite::NewRevision {
                expected_current: previous.map(|m| &m.profile),
                profile_json: &draft.profile_json,
            }
        } else {
            ProfileWrite::ExistingRevision
        },
        actor: "owner",
        now_ms: 10,
    }
}

fn counts(conn: &Connection) -> [i64; 7] {
    [
        "agent_role_profiles",
        "agent_role_profile_revisions",
        "persistent_agents",
        "persistent_agent_revisions",
        "hive_project_specialists",
        "hive_project_specialist_revisions",
        "hive_project_specialist_operations",
    ]
    .map(|table| {
        conn.query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |row| {
            row.get(0)
        })
        .unwrap()
    })
}

#[test]
fn bundle_publishes_all_revisions_once_and_replays_original_receipt() {
    let mut conn = memory();
    let first = fixture("p", "one", 1, 1, SpecialistState::Active);
    let mut request = input(&first, None, "op-one", true);
    let receipt = save_bundle(&mut conn, &request).unwrap();
    assert_eq!(counts(&conn), [1; 7]);
    request.now_ms = 20;
    assert_eq!(save_bundle(&mut conn, &request).unwrap(), receipt);
    assert_eq!(counts(&conn), [1; 7]);
    let second = fixture("p", "one", 2, 2, SpecialistState::Paused);
    let next = input(&second, Some(&first.membership), "op-two", true);
    save_bundle(&mut conn, &next).unwrap();
    assert_eq!(counts(&conn), [1, 2, 1, 2, 1, 2, 2]);
    // Replay is a receipt, not a second write or a new interpretation.
    assert_eq!(save_bundle(&mut conn, &request).unwrap(), receipt);
    assert_eq!(counts(&conn), [1, 2, 1, 2, 1, 2, 2]);
    let mut bad = fixture("p", "one", 1, 1, SpecialistState::Active);
    bad.membership.priority = 2;
    assert!(matches!(
        save_bundle(&mut conn, &input(&bad, None, "op-one", true)),
        Err(SpecialistStoreError::ReplayConflict)
    ));
    assert!(matches!(
        save_bundle(
            &mut conn,
            &input(&second, Some(&first.membership), "op-stale", true)
        ),
        Err(SpecialistStoreError::Stale("binding"))
    ));
    assert_eq!(counts(&conn), [1, 2, 1, 2, 1, 2, 2]);

    let p = load_current(&conn, "p", &first.membership.project_binding_digest, "one")
        .unwrap()
        .unwrap();
    assert_eq!(p.membership, second.membership);
    assert_eq!(p.agent_json, second.agent_json);
    assert_eq!(p.profile_json, second.profile_json);
    let old = load_historical(
        &conn,
        "p",
        &first.membership.project_binding_digest,
        "one",
        1,
    )
    .unwrap()
    .unwrap();
    assert_eq!(old.membership, first.membership);
    assert_eq!(old.profile_json, first.profile_json);

    let metadata: Vec<u8> = conn.query_row(
        "SELECT receipt_json FROM hive_project_specialist_operations WHERE operation_id='op-one'",
        [],
        |row| row.get(0),
    ).unwrap();
    assert!(!String::from_utf8(metadata)
        .unwrap()
        .contains("canonical profile instruction fixture"));
}

#[test]
fn historical_profile_is_pinned_without_replacing_current_profile() {
    let mut conn = memory();
    let first = fixture("p", "one", 1, 1, SpecialistState::Active);
    save_bundle(&mut conn, &input(&first, None, "create", true)).unwrap();
    let second = fixture("p", "one", 2, 2, SpecialistState::Active);
    save_bundle(
        &mut conn,
        &input(&second, Some(&first.membership), "new-profile", true),
    )
    .unwrap();
    let third = fixture("p", "one", 3, 1, SpecialistState::Paused);
    save_bundle(
        &mut conn,
        &input(&third, Some(&second.membership), "pin-old", false),
    )
    .unwrap();
    let loaded = load_current(&conn, "p", &first.membership.project_binding_digest, "one")
        .unwrap()
        .unwrap();
    assert_eq!(loaded.membership, third.membership);
    assert_eq!(loaded.profile_json, first.profile_json);
    let current = current_profile(&conn, &third.membership.profile_id)
        .unwrap()
        .unwrap();
    assert_eq!(current.0, 2);
    assert_eq!(current.1, second.membership.profile.hash);
    assert_eq!(current.2, second.profile_json);
    assert_eq!(counts(&conn), [1, 2, 1, 3, 1, 3, 3]);

    let absent = fixture("p", "one", 4, 99, SpecialistState::Active);
    assert!(matches!(
        save_bundle(
            &mut conn,
            &input(&absent, Some(&third.membership), "missing-history", false)
        ),
        Err(SpecialistStoreError::Missing("profile_history"))
    ));
    let mut wrong = fixture("p", "one", 4, 1, SpecialistState::Active);
    wrong.membership.profile.hash = "f".repeat(64);
    let mut agent: Value = serde_json::from_slice(&wrong.agent_json).unwrap();
    agent["role_profile_ref"]["content_hash"] =
        Value::String(wrong.membership.profile.hash.clone());
    wrong.agent_json = serde_json::to_vec(&agent).unwrap();
    assert!(matches!(
        save_bundle(
            &mut conn,
            &input(&wrong, Some(&third.membership), "wrong-hash", false)
        ),
        Err(SpecialistStoreError::HashMismatch("profile_history"))
    ));
    assert_eq!(counts(&conn), [1, 2, 1, 3, 1, 3, 3]);
}

#[test]
fn failure_after_canonical_writes_rolls_back_everything() {
    let mut conn = memory();
    conn.execute_batch(
        "CREATE TRIGGER reject_receipt BEFORE INSERT ON hive_project_specialist_operations
         BEGIN SELECT RAISE(ABORT, 'fixture failure'); END;",
    )
    .unwrap();
    let first = fixture("p", "one", 1, 1, SpecialistState::Active);
    let request = input(&first, None, "retry", true);
    assert!(matches!(
        save_bundle(&mut conn, &request),
        Err(SpecialistStoreError::Sqlite(_))
    ));
    assert_eq!(counts(&conn), [0; 7]);
    // Silent no-op trigger must also fail the atomic publication, even though
    // SQLite itself reports no exception for the ignored insertion.
    conn.execute_batch(
        "DROP TRIGGER reject_receipt;
         CREATE TRIGGER ignore_receipt BEFORE INSERT ON hive_project_specialist_operations
         BEGIN SELECT RAISE(IGNORE); END;",
    )
    .unwrap();
    assert!(matches!(
        save_bundle(&mut conn, &request),
        Err(SpecialistStoreError::Integrity("receipt_insert"))
    ));
    assert_eq!(counts(&conn), [0; 7]);
    conn.execute_batch("DROP TRIGGER ignore_receipt;").unwrap();
    save_bundle(&mut conn, &request).unwrap();
    assert_eq!(counts(&conn), [1; 7]);
    // A failure revising existing rows rolls back the former current values too.
    conn.execute_batch(
        "CREATE TRIGGER reject_history BEFORE INSERT ON hive_project_specialist_revisions
         BEGIN SELECT RAISE(ABORT, 'fixture failure'); END;",
    )
    .unwrap();
    let second = fixture("p", "one", 2, 2, SpecialistState::Paused);
    assert!(matches!(
        save_bundle(
            &mut conn,
            &input(&second, Some(&first.membership), "revision", true)
        ),
        Err(SpecialistStoreError::Sqlite(_))
    ));
    assert_eq!(counts(&conn), [1; 7]);
    let loaded = load_current(&conn, "p", &first.membership.project_binding_digest, "one")
        .unwrap()
        .unwrap();
    assert_eq!(loaded.membership, first.membership);
    assert_eq!(loaded.agent_json, first.agent_json);
    assert_eq!(loaded.profile_json, first.profile_json);
}

#[test]
fn concurrent_expected_revision_has_exactly_one_winner() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("cas.sqlite");
    let mut conn = Connection::open(&path).unwrap();
    conn.pragma_update(None, "journal_mode", "WAL").unwrap();
    install(&conn);
    let first = fixture("p", "one", 1, 1, SpecialistState::Active);
    save_bundle(&mut conn, &input(&first, None, "create", true)).unwrap();
    drop(conn);

    let barrier = Arc::new(Barrier::new(2));
    let handles: Vec<_> = (0..2)
        .map(|worker| {
            let path = path.clone();
            let barrier = barrier.clone();
            let expected = first.membership.clone();
            std::thread::spawn(move || {
                let mut conn = Connection::open(path).unwrap();
                conn.busy_timeout(Duration::from_secs(5)).unwrap();
                let state = if worker == 0 {
                    SpecialistState::Active
                } else {
                    SpecialistState::Paused
                };
                let draft = fixture("p", "one", 2, 2, state);
                let operation = format!("worker-{worker}");
                barrier.wait();
                save_bundle(&mut conn, &input(&draft, Some(&expected), &operation, true))
            })
        })
        .collect();
    let results: Vec<_> = handles.into_iter().map(|h| h.join().unwrap()).collect();
    assert_eq!(results.iter().filter(|r| r.is_ok()).count(), 1);
    assert_eq!(
        results
            .iter()
            .filter(|r| matches!(r, Err(SpecialistStoreError::Stale("binding"))))
            .count(),
        1
    );
    let conn = Connection::open(path).unwrap();
    assert_eq!(counts(&conn), [1, 2, 1, 2, 1, 2, 2]);
    let actual = load_current(&conn, "p", &first.membership.project_binding_digest, "one")
        .unwrap()
        .unwrap();
    let winner = results.into_iter().find_map(|r| r.ok()).unwrap();
    assert_eq!(winner.agent, actual.membership.agent);
    assert_eq!(winner.state, actual.membership.state);
}

#[test]
fn exact_project_keyset_has_no_global_cap_or_prefix_collision() {
    let mut conn = memory();
    for index in 0..260 {
        let id = format!("agent-{index:03}");
        let draft = fixture("p", &id, 1, 1, SpecialistState::Active);
        save_bundle(&mut conn, &input(&draft, None, &format!("op-{id}"), true)).unwrap();
    }
    let foreign = fixture("p-long", "long-one", 1, 1, SpecialistState::Active);
    save_bundle(&mut conn, &input(&foreign, None, "foreign", true)).unwrap();
    let digest = sha(b"root:p");
    let mut cursor = None;
    let mut ids = Vec::new();
    loop {
        let page = list_project(&conn, "p", &digest, cursor.as_deref(), MAX_PAGE_SIZE).unwrap();
        assert!(page.rows.iter().all(|m| m.project_id == "p"));
        ids.extend(page.rows.into_iter().map(|m| m.specialist_id));
        cursor = page.next_after;
        if cursor.is_none() {
            break;
        }
    }
    assert_eq!(
        ids,
        (0..260)
            .map(|i| format!("agent-{i:03}"))
            .collect::<Vec<_>>()
    );
    let page = list_project(
        &conn,
        "p-long",
        &foreign.membership.project_binding_digest,
        None,
        1,
    )
    .unwrap();
    assert_eq!(page.rows, vec![foreign.membership.clone()]);
    assert!(page.next_after.is_none());
    assert!(load_current(&conn, "p", &digest, "long-one")
        .unwrap()
        .is_none());
    assert!(matches!(
        list_project(&conn, "p", &sha(b"new root"), None, 1),
        Err(SpecialistStoreError::Integrity("project_binding_digest"))
    ));
    assert!(matches!(
        list_project(&conn, "p", &digest, None, MAX_PAGE_SIZE + 1),
        Err(SpecialistStoreError::Invalid("page"))
    ));
}

#[test]
fn invalid_scope_hash_policy_and_legacy_agent_do_not_partially_save() {
    let mut conn = memory();
    let mut draft = fixture("p", "one", 1, 1, SpecialistState::Active);
    draft.membership.model_policy_json = r#"{"kind":"inherit","credential":"secret"}"#.to_owned();
    draft.membership.model_policy_hash = sha(draft.membership.model_policy_json.as_bytes());
    assert!(matches!(
        save_bundle(&mut conn, &input(&draft, None, "policy", true)),
        Err(SpecialistStoreError::Invalid("model_policy_json"))
    ));
    let mut draft = fixture("p", "one", 1, 1, SpecialistState::Active);
    draft.membership.model_policy_hash = "0".repeat(64);
    assert!(matches!(
        save_bundle(&mut conn, &input(&draft, None, "policy-hash", true)),
        Err(SpecialistStoreError::HashMismatch("model_policy_hash"))
    ));
    let mut draft = fixture("p", "one", 1, 1, SpecialistState::Active);
    let mut agent: Value = serde_json::from_slice(&draft.agent_json).unwrap();
    agent["organization_scope"]["id"] = Value::String("p-long".to_owned());
    draft.agent_json = serde_json::to_vec(&agent).unwrap();
    assert!(matches!(
        save_bundle(&mut conn, &input(&draft, None, "scope", true)),
        Err(SpecialistStoreError::Integrity("agent_pin"))
    ));
    assert_eq!(counts(&conn), [0; 7]);

    let draft = fixture("p", "one", 1, 1, SpecialistState::Active);
    let m = &draft.membership;
    assert!(persistent_agent_registry_store::save_agent_revision(
        &conn,
        persistent_agent_registry_store::SaveAgentRevisionInput {
            id: &m.specialist_id,
            revision: m.agent.revision,
            status: "active",
            content_hash: &m.agent.hash,
            agent_json: &draft.agent_json,
            actor: "legacy",
            now_ms: 1,
        },
    )
    .unwrap());
    assert!(matches!(
        save_bundle(&mut conn, &input(&draft, None, "adoption", true)),
        Err(SpecialistStoreError::Stale("agent"))
    ));
    assert_eq!(counts(&conn), [0, 0, 1, 1, 0, 0, 0]);
    assert!(
        list_project(&conn, "p", &m.project_binding_digest, None, 10)
            .unwrap()
            .rows
            .is_empty()
    );
}

#[test]
fn startup_adds_sidecar_to_old_current_schema_and_archive_can_restore() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("journal.db");
    let mut database = LocalDatabase::open(&path).unwrap();
    let version = database.schema_version().unwrap();
    let legacy = fixture("other", "legacy", 3, 5, SpecialistState::Active);
    let m = &legacy.membership;
    // Existing wrappers deliberately still accept newer-only revision gaps.
    assert!(agent_role_profiles_store::save_revision(
        database.connection(),
        &m.profile_id,
        m.profile.revision,
        &m.profile.hash,
        &legacy.profile_json,
        1
    )
    .unwrap());
    assert!(persistent_agent_registry_store::save_agent_revision(
        database.connection(),
        persistent_agent_registry_store::SaveAgentRevisionInput {
            id: &m.specialist_id,
            revision: m.agent.revision,
            status: "active",
            content_hash: &m.agent.hash,
            agent_json: &legacy.agent_json,
            actor: "legacy",
            now_ms: 1,
        }
    )
    .unwrap());
    database
        .connection_mut()
        .execute_batch(
            "DROP TABLE hive_specialist_assignments;
         DROP TABLE hive_project_specialists;
         DROP TABLE hive_project_specialist_revisions;
         DROP TABLE hive_project_specialist_operations;",
        )
        .unwrap();
    drop(database);

    let mut database = LocalDatabase::open(&path).unwrap();
    assert_eq!(database.schema_version().unwrap(), version);
    assert_eq!(
        persistent_agent_registry_store::load_agent(database.connection(), "legacy").unwrap(),
        Some(legacy.agent_json)
    );
    assert_eq!(
        agent_role_profiles_store::load_json(
            database.connection(),
            &m.profile_id,
            m.profile.revision
        )
        .unwrap(),
        Some(legacy.profile_json)
    );
    assert!(list_project(
        database.connection(),
        "other",
        &m.project_binding_digest,
        None,
        10
    )
    .unwrap()
    .rows
    .is_empty());
    let first = fixture("p", "one", 1, 1, SpecialistState::Active);
    save_bundle(
        database.connection_mut(),
        &input(&first, None, "create", true),
    )
    .unwrap();
    let archived = fixture("p", "one", 2, 1, SpecialistState::Archived);
    save_bundle(
        database.connection_mut(),
        &input(&archived, Some(&first.membership), "archive", false),
    )
    .unwrap();
    drop(database);

    let mut database = LocalDatabase::open(&path).unwrap();
    let saved = load_current(
        database.connection(),
        "p",
        &first.membership.project_binding_digest,
        "one",
    )
    .unwrap()
    .unwrap();
    assert_eq!(saved.membership.state, SpecialistState::Archived);
    assert_eq!(saved.profile_json, first.profile_json);
    let restored = fixture("p", "one", 3, 1, SpecialistState::Active);
    save_bundle(
        database.connection_mut(),
        &input(&restored, Some(&archived.membership), "restore", false),
    )
    .unwrap();
    let old = load_historical(
        database.connection(),
        "p",
        &first.membership.project_binding_digest,
        "one",
        2,
    )
    .unwrap()
    .unwrap();
    assert_eq!(old.membership.state, SpecialistState::Archived);
    assert_eq!(old.agent_json, archived.agent_json);
    let current = load_current(
        database.connection(),
        "p",
        &first.membership.project_binding_digest,
        "one",
    )
    .unwrap()
    .unwrap();
    assert_eq!(current.membership.state, SpecialistState::Active);
    assert_eq!(counts(database.connection()), [2, 2, 2, 4, 1, 3, 3]);
}

#[test]
fn tampered_canonical_payload_or_newer_outside_edit_is_not_no_match() {
    let mut conn = memory();
    let first = fixture("p", "one", 1, 1, SpecialistState::Active);
    save_bundle(&mut conn, &input(&first, None, "create", true)).unwrap();
    let mut altered: Value = serde_json::from_slice(&first.agent_json).unwrap();
    altered["display_name"] = Value::String("tampered".to_owned());
    conn.execute(
        "UPDATE persistent_agent_revisions SET agent_json=?1 WHERE agent_id='one' AND revision=1",
        [serde_json::to_vec(&altered).unwrap()],
    )
    .unwrap();
    assert!(matches!(
        load_current(&conn, "p", &first.membership.project_binding_digest, "one"),
        Err(SpecialistStoreError::HashMismatch("agent_bytes_hash"))
    ));
    conn.execute(
        "UPDATE persistent_agent_revisions SET agent_json=?1 WHERE agent_id='one' AND revision=1",
        [&first.agent_json],
    )
    .unwrap();
    let next = fixture("p", "one", 2, 1, SpecialistState::Active);
    assert!(persistent_agent_registry_store::save_agent_revision(
        &conn,
        persistent_agent_registry_store::SaveAgentRevisionInput {
            id: "one",
            revision: 2,
            status: "active",
            content_hash: &next.membership.agent.hash,
            agent_json: &next.agent_json,
            actor: "legacy",
            now_ms: 2,
        }
    )
    .is_err());
    // The managed registry correctly refuses the generic revision. Exercise
    // the independent fail-closed read path using a deliberately corrupted
    // synthetic journal, as if an external writer bypassed the Core owner.
    assert_eq!(
        load_current(&conn, "p", &first.membership.project_binding_digest, "one")
            .unwrap()
            .unwrap()
            .membership,
        first.membership
    );
    let transaction = conn.transaction().unwrap();
    transaction
        .execute(
            "INSERT INTO persistent_agent_revisions
             (agent_id, revision, content_hash, agent_json, actor, created_at_ms)
             VALUES ('one', 2, ?1, ?2, 'external-fixture', 2)",
            rusqlite::params![next.membership.agent.hash, next.agent_json],
        )
        .unwrap();
    assert_eq!(
        transaction
            .execute(
                "UPDATE persistent_agents
                 SET revision=2, content_hash=?1, agent_json=?2, updated_at_ms=2
                 WHERE id='one' AND revision=1",
                rusqlite::params![next.membership.agent.hash, next.agent_json],
            )
            .unwrap(),
        1
    );
    transaction.commit().unwrap();
    assert!(matches!(
        list_project(
            &conn,
            "p",
            &first.membership.project_binding_digest,
            None,
            10
        ),
        Err(SpecialistStoreError::Stale("agent"))
    ));
    assert!(load_historical(
        &conn,
        "p",
        &first.membership.project_binding_digest,
        "one",
        1
    )
    .unwrap()
    .is_some());
}

#[test]
fn strict_profile_cas_and_credential_free_policy_are_explicit() {
    let mut conn = memory();
    let mut first = fixture("p", "one", 1, 1, SpecialistState::Active);
    first.membership.model_policy_json = serde_json::json!({
        "kind": "pinned",
        "route": {
            "backend": "model_gateway",
            "route_ref": "rout",
            "provider": "openai_compatible",
            "provider_profile": "rout",
        },
        "model": {"kind":"pinned","model":"qwen/qwen4-35b"},
        "reasoning_effort": {"kind":"pinned","effort":"medium"},
    })
    .to_string();
    first.membership.model_policy_hash = sha(first.membership.model_policy_json.as_bytes());
    save_bundle(&mut conn, &input(&first, None, "create", true)).unwrap();
    let second = fixture("p", "one", 2, 2, SpecialistState::Active);
    let mut stale = input(
        &second,
        Some(&first.membership),
        "wrong-current-profile",
        true,
    );
    let wrong = RevisionPin {
        revision: 1,
        hash: "a".repeat(64),
    };
    stale.profile = ProfileWrite::NewRevision {
        expected_current: Some(&wrong),
        profile_json: &second.profile_json,
    };
    assert!(matches!(
        save_bundle(&mut conn, &stale),
        Err(SpecialistStoreError::HashMismatch("profile"))
    ));
    assert_eq!(counts(&conn), [1; 7]);
    let mut wrong_agent = input(&second, Some(&first.membership), "wrong-agent", true);
    wrong_agent.expected_agent = Some(&wrong);
    assert!(matches!(
        save_bundle(&mut conn, &wrong_agent),
        Err(SpecialistStoreError::HashMismatch("binding_agent"))
    ));
    save_bundle(
        &mut conn,
        &input(&second, Some(&first.membership), "advance", true),
    )
    .unwrap();

    let third = fixture("p", "one", 3, 1, SpecialistState::Paused);
    save_bundle(
        &mut conn,
        &input(&third, Some(&second.membership), "old-pin", false),
    )
    .unwrap();
    let fourth = fixture("p", "one", 4, 2, SpecialistState::Active);
    // Third pins revision 1 while the current profile is revision 2.
    assert!(matches!(
        save_bundle(
            &mut conn,
            &input(&fourth, Some(&third.membership), "stale-profile", true)
        ),
        Err(SpecialistStoreError::Stale("profile"))
    ));
    assert_eq!(counts(&conn), [1, 2, 1, 3, 1, 3, 3]);
    assert!(matches!(
        list_project(
            &conn,
            "p",
            &first.membership.project_binding_digest,
            Some("../x"),
            1
        ),
        Err(SpecialistStoreError::Invalid("page"))
    ));
}

#[test]
fn manual_create_requires_new_owned_agent_and_profile() {
    let mut conn = memory();
    let draft = fixture("p", "one", 1, 1, SpecialistState::Active);
    let m = &draft.membership;
    assert!(agent_role_profiles_store::save_revision(
        &conn,
        &m.profile_id,
        m.profile.revision,
        &m.profile.hash,
        &draft.profile_json,
        1,
    )
    .unwrap());
    assert!(matches!(
        save_bundle(&mut conn, &input(&draft, None, "existing-only", false)),
        Err(SpecialistStoreError::Integrity("profile_owner"))
    ));
    assert_eq!(counts(&conn), [1, 1, 0, 0, 0, 0, 0]);
}

#[test]
fn schema_192_migrates_existing_191_and_preserves_device_hub() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("migration-v191-to-v192.db");
    let backup = path.with_extension("db.bak");
    let database = LocalDatabase::open(&path).unwrap();
    assert_eq!(database.schema_version().unwrap(), crate::SCHEMA_VERSION);
    assert_eq!(counts(database.connection()), [0; 7]);
    drop(database);
    {
        let connection = Connection::open(&path).unwrap();
        connection
            .execute_batch(
                "PRAGMA journal_mode = DELETE;
             DROP TABLE automation_scheduled_workflow_links;
             DROP TABLE automation_schedule_chat_policies;
             DROP TABLE hive_specialist_assignments;
             DROP TABLE hive_project_specialist_operations;
             DROP TABLE hive_project_specialist_revisions;
             DROP TABLE hive_project_specialists;
             INSERT OR REPLACE INTO device_hub_settings
                 (singleton_id, emergency_stop, execution_enabled, updated_at_ms)
                 VALUES (1, 1, 0, 12345);
             PRAGMA user_version = 191;",
            )
            .unwrap();
        assert_eq!(
            connection.query_row("SELECT COUNT(*) FROM sqlite_master WHERE (name LIKE 'hive_project_specialist%' OR name = 'hive_specialist_assignments')", [], |row| row.get::<_, i64>(0)).unwrap(),
            0
        );
    }
    assert!(!backup.exists());
    assert!(LocalDatabase::open_prepared(&path).is_err());
    let mut database = LocalDatabase::open(&path).unwrap();
    assert_eq!(database.schema_version().unwrap(), crate::SCHEMA_VERSION);
    assert!(backup.exists());
    let original =
        Connection::open_with_flags(&backup, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
    assert_eq!(
        original
            .query_row("PRAGMA user_version", [], |row| row.get::<_, u32>(0))
            .unwrap(),
        191
    );
    let read_settings = |conn: &Connection| {
        conn.query_row(
            "SELECT emergency_stop, execution_enabled, updated_at_ms FROM device_hub_settings WHERE singleton_id=1",
            [],
            |row| Ok((row.get::<_, i64>(0)?, row.get::<_, i64>(1)?, row.get::<_, i64>(2)?)),
        ).unwrap()
    };
    assert_eq!(read_settings(&original), (1, 0, 12345));
    assert_eq!(read_settings(database.connection()), (1, 0, 12345));
    assert_eq!(counts(database.connection()), [0; 7]);
    let first = fixture("project", "new-specialist", 1, 1, SpecialistState::Active);
    save_bundle(
        database.connection_mut(),
        &input(&first, None, "upgrade-create", true),
    )
    .unwrap();
    drop(database);
    let reopened = LocalDatabase::open_prepared(&path).unwrap();
    assert_eq!(counts(reopened.connection()), [1; 7]);
    let saved = load_current(
        reopened.connection(),
        "project",
        &first.membership.project_binding_digest,
        "new-specialist",
    )
    .unwrap()
    .unwrap();
    assert_eq!(saved.membership.profile, first.membership.profile);
    assert_eq!(saved.profile_json, first.profile_json);
    assert_eq!(read_settings(reopened.connection()), (1, 0, 12345));
}

#[test]
fn schema_192_migration_is_transactional_without_startup_installers() {
    let mut connection = Connection::open_in_memory().unwrap();
    connection
        .execute_batch("PRAGMA user_version = 191;")
        .unwrap();
    let installed = |conn: &Connection| {
        conn.query_row(
            "SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name IN ('hive_project_specialists','hive_project_specialist_revisions','hive_project_specialist_operations','hive_specialist_assignments')",
            [],
            |row| row.get::<_, i64>(0),
        ).unwrap()
    };
    let live_index = |conn: &Connection| {
        conn.query_row(
            "SELECT COUNT(*) FROM sqlite_master WHERE type='index' AND name='hive_specialist_assignments_live'",
            [],
            |row| row.get::<_, i64>(0),
        )
        .unwrap()
    };
    {
        let transaction = connection.transaction().unwrap();
        crate::migrations::v192::apply(&transaction, 191).unwrap();
        assert_eq!(installed(&transaction), 4);
        assert_eq!(live_index(&transaction), 1);
        assert_eq!(
            transaction
                .query_row("PRAGMA user_version", [], |row| row.get::<_, u32>(0))
                .unwrap(),
            192
        );
        transaction.rollback().unwrap();
    }
    assert_eq!(installed(&connection), 0);
    assert_eq!(live_index(&connection), 0);
    assert_eq!(
        connection
            .query_row("PRAGMA user_version", [], |row| row.get::<_, u32>(0))
            .unwrap(),
        191
    );
    let transaction = connection.transaction().unwrap();
    crate::migrations::v192::apply(&transaction, 191).unwrap();
    transaction.commit().unwrap();
    assert_eq!(installed(&connection), 4);
    assert_eq!(live_index(&connection), 1);
    assert_eq!(
        connection
            .query_row("PRAGMA user_version", [], |row| row.get::<_, u32>(0))
            .unwrap(),
        192
    );
}

#[test]
fn storage_policy_syntax_matches_contract_and_rejects_path_like_routes() {
    let mut conn = memory();
    for (route, model, effort) in [
        ("other/route", "vendor/model", "medium"),
        ("route", "vendor/../model", "medium"),
        ("route", "vendor/model", "invalid:effort"),
    ] {
        let mut draft = fixture("project", "syntax", 1, 1, SpecialistState::Active);
        draft.membership.model_policy_json = serde_json::json!({
            "kind": "pinned",
            "route": {
                "backend": "model_gateway",
                "route_ref": route,
                "provider": "openai_compatible",
                "provider_profile": "rout",
            },
            "model": {"kind":"pinned","model":model},
            "reasoning_effort": {"kind":"pinned","effort":effort},
        })
        .to_string();
        draft.membership.model_policy_hash = sha(draft.membership.model_policy_json.as_bytes());
        assert!(matches!(
            save_bundle(&mut conn, &input(&draft, None, "invalid-syntax", true)),
            Err(SpecialistStoreError::Invalid("model_policy"))
        ));
        assert_eq!(counts(&conn), [0; 7]);
    }
}

fn reservation(m: &SpecialistMembership, suffix: &str) -> AssignmentReservation {
    AssignmentReservation {
        assignment_id: format!("assignment-{suffix}"),
        project_id: m.project_id.clone(),
        project_binding_digest: m.project_binding_digest.clone(),
        specialist_id: m.specialist_id.clone(),
        binding_revision: m.binding_revision,
        agent: m.agent.clone(),
        profile_id: m.profile_id.clone(),
        profile: m.profile.clone(),
        root_task_id: "root-task".into(),
        child_task_id: format!("child-{suffix}"),
        execution_owner_id: "core".into(),
        owner_generation: format!("generation-{suffix}"),
        assignment_pin_digest: sha(format!("pin-{suffix}").as_bytes()),
        admitted_at_ms: 20,
    }
}

#[test]
fn durable_assignment_fence_survives_reopen_unknown_and_event_independence() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("assignment-fence.db");
    let mut conn = Connection::open(&path).unwrap();
    install(&conn);
    let first = fixture("p", "one", 1, 1, SpecialistState::Active);
    save_bundle(&mut conn, &input(&first, None, "create", true)).unwrap();
    let old = reservation(&first.membership, "old");
    reserve_assignment(&mut conn, &old).unwrap();
    mark_assignment_running(&mut conn, &old, 21).unwrap();
    assert!(matches!(
        mark_assignment_running(&mut conn, &old, 21),
        Err(SpecialistStoreError::AssignmentConflict)
    ));
    drop(conn);
    let mut conn = Connection::open(&path).unwrap();
    // No generic journal event tables were created; the assignment alone is
    // authoritative even after a crash/restart or event retention pruning.
    let other = reservation(&first.membership, "other");
    assert!(matches!(
        reserve_assignment(&mut conn, &other),
        Err(SpecialistStoreError::AssignmentBusy)
    ));
    let mut forged = old.clone();
    forged.owner_generation = "new-generation".into();
    assert!(matches!(
        finish_assignment(&mut conn, &forged, AssignmentTerminal::Completed, 22),
        Err(SpecialistStoreError::AssignmentConflict)
    ));
    mark_assignment_unknown(&mut conn, &old, 22).unwrap();
    drop(conn);
    let mut conn = Connection::open(&path).unwrap();
    let status = assignment_status_for_specialist(
        &conn,
        "p",
        &first.membership.project_binding_digest,
        "one",
    )
    .unwrap()
    .unwrap();
    assert_eq!(status.state, AssignmentState::Unknown);
    assert_eq!(status.terminal_at_ms, None);
    assert!(matches!(
        finish_assignment(&mut conn, &old, AssignmentTerminal::Completed, 23),
        Err(SpecialistStoreError::AssignmentConflict)
    ));
    assert!(matches!(
        reserve_assignment(&mut conn, &other),
        Err(SpecialistStoreError::AssignmentBusy)
    ));
    let update = fixture("p", "one", 2, 1, SpecialistState::Archived);
    assert!(matches!(
        save_bundle(
            &mut conn,
            &input(&update, Some(&first.membership), "archive", false)
        ),
        Err(SpecialistStoreError::AssignmentBusy)
    ));
}

#[test]
fn pre_dispatch_terminal_transition_only_closes_exact_reserved_rows() {
    let mut conn = memory();
    let first = fixture("p", "one", 1, 1, SpecialistState::Active);
    save_bundle(&mut conn, &input(&first, None, "create", true)).unwrap();

    let reserved = reservation(&first.membership, "reserved-pre-dispatch");
    reserve_assignment(&mut conn, &reserved).unwrap();
    let mut forged = reserved.clone();
    forged.owner_generation = "foreign-generation".into();
    assert!(matches!(
        fail_reserved_assignment(&mut conn, &forged, 21),
        Err(SpecialistStoreError::AssignmentConflict)
    ));
    fail_reserved_assignment(&mut conn, &reserved, 21).unwrap();
    // An exact terminal replay is idempotent.
    fail_reserved_assignment(&mut conn, &reserved, 22).unwrap();
    let failed = load_assignment(&conn, &reserved.assignment_id)
        .unwrap()
        .unwrap();
    assert_eq!(failed.state, AssignmentState::Failed);
    assert_eq!(failed.terminal_at_ms, Some(21));

    let cancelled = reservation(&first.membership, "cancelled-pre-dispatch");
    reserve_assignment(&mut conn, &cancelled).unwrap();
    cancel_reserved_assignment(&mut conn, &cancelled, 21).unwrap();
    cancel_reserved_assignment(&mut conn, &cancelled, 22).unwrap();
    assert_eq!(
        load_assignment(&conn, &cancelled.assignment_id)
            .unwrap()
            .unwrap()
            .state,
        AssignmentState::Cancelled
    );

    let running = reservation(&first.membership, "running-pre-dispatch");
    reserve_assignment(&mut conn, &running).unwrap();
    mark_assignment_running(&mut conn, &running, 21).unwrap();
    assert!(matches!(
        fail_reserved_assignment(&mut conn, &running, 22),
        Err(SpecialistStoreError::AssignmentConflict)
    ));
    assert_eq!(
        assignment_status_for_specialist(
            &conn,
            "p",
            &first.membership.project_binding_digest,
            "one",
        )
        .unwrap()
        .unwrap()
        .state,
        AssignmentState::Running
    );

    mark_assignment_unknown(&mut conn, &running, 23).unwrap();
    assert!(matches!(
        cancel_reserved_assignment(&mut conn, &running, 24),
        Err(SpecialistStoreError::AssignmentConflict)
    ));
    assert_eq!(
        assignment_status_for_specialist(
            &conn,
            "p",
            &first.membership.project_binding_digest,
            "one",
        )
        .unwrap()
        .unwrap()
        .state,
        AssignmentState::Unknown
    );
}

#[test]
fn confirmed_terminal_releases_once_without_reusing_old_identity() {
    let mut conn = memory();
    let first = fixture("p", "one", 1, 1, SpecialistState::Active);
    save_bundle(&mut conn, &input(&first, None, "create", true)).unwrap();
    let old = reservation(&first.membership, "old");
    reserve_assignment(&mut conn, &old).unwrap();
    assert!(matches!(
        finish_assignment(&mut conn, &old, AssignmentTerminal::Completed, 21),
        Err(SpecialistStoreError::AssignmentConflict)
    ));
    mark_assignment_running(&mut conn, &old, 21).unwrap();
    finish_assignment(&mut conn, &old, AssignmentTerminal::Completed, 22).unwrap();
    finish_assignment(&mut conn, &old, AssignmentTerminal::Completed, 30).unwrap();
    assert_eq!(
        load_assignment(&conn, &old.assignment_id)
            .unwrap()
            .unwrap()
            .terminal_at_ms,
        Some(22)
    );
    assert!(matches!(
        reserve_assignment(&mut conn, &old),
        Err(SpecialistStoreError::AssignmentConflict)
    ));
    let second = fixture("p", "one", 2, 1, SpecialistState::Active);
    save_bundle(
        &mut conn,
        &input(&second, Some(&first.membership), "edit", false),
    )
    .unwrap();
    assert!(matches!(
        reserve_assignment(&mut conn, &reservation(&first.membership, "stale")),
        Err(SpecialistStoreError::AssignmentConflict)
    ));
    let new = reservation(&second.membership, "new");
    reserve_assignment(&mut conn, &new).unwrap();
    finish_assignment(&mut conn, &new, AssignmentTerminal::Cancelled, 21).unwrap();
    assert!(assignment_status_for_specialist(
        &conn,
        "p",
        &first.membership.project_binding_digest,
        "one"
    )
    .unwrap()
    .is_none());
}

#[test]
fn independent_sqlite_connections_reserve_exactly_one_assignment() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("assignment-race.db");
    let mut conn = Connection::open(&path).unwrap();
    conn.pragma_update(None, "journal_mode", "WAL").unwrap();
    install(&conn);
    let first = fixture("p", "one", 1, 1, SpecialistState::Active);
    save_bundle(&mut conn, &input(&first, None, "create", true)).unwrap();
    drop(conn);
    let barrier = Arc::new(Barrier::new(2));
    let handles: Vec<_> = (0..2)
        .map(|worker| {
            let path = path.clone();
            let barrier = barrier.clone();
            let a = reservation(&first.membership, &format!("worker-{worker}"));
            std::thread::spawn(move || {
                let mut conn = Connection::open(path).unwrap();
                conn.busy_timeout(Duration::from_secs(5)).unwrap();
                barrier.wait();
                reserve_assignment(&mut conn, &a)
            })
        })
        .collect();
    let results: Vec<_> = handles
        .into_iter()
        .map(|handle| handle.join().unwrap())
        .collect();
    assert_eq!(results.iter().filter(|r| r.is_ok()).count(), 1);
    assert_eq!(
        results
            .iter()
            .filter(|r| matches!(r, Err(SpecialistStoreError::AssignmentBusy)))
            .count(),
        1
    );
    let conn = Connection::open(path).unwrap();
    let row = assignment_status_for_specialist(
        &conn,
        "p",
        &first.membership.project_binding_digest,
        "one",
    )
    .unwrap()
    .unwrap();
    assert_eq!(row.state, AssignmentState::Reserved);
    assert_eq!(row, results.into_iter().find_map(|r| r.ok()).unwrap());
}

#[test]
fn owner_receipt_is_exact_historical_evidence_and_never_redelivers() {
    let mut conn = memory();
    let first = fixture("p", "one", 1, 1, SpecialistState::Active);
    let hash = sha(b"original owner request");
    let mut request = input(&first, None, "owner-create", true);
    request.owner_request_hash = Some(&hash);
    let receipt = save_bundle(&mut conn, &request).unwrap();
    let second = fixture("p", "one", 2, 2, SpecialistState::Paused);
    save_bundle(
        &mut conn,
        &input(&second, Some(&first.membership), "edit", true),
    )
    .unwrap();
    let lookup = lookup_owner_receipt(
        &conn,
        "p",
        &first.membership.project_binding_digest,
        "owner-create",
        &hash,
    )
    .unwrap()
    .unwrap();
    assert_eq!(lookup.0, receipt);
    assert_eq!(lookup.1.profile_json, first.profile_json);
    assert_eq!(lookup.1.agent_json, first.agent_json);
    assert_eq!(counts(&conn), [1, 2, 1, 2, 1, 2, 2]);
    assert!(matches!(
        lookup_owner_receipt(
            &conn,
            "p",
            &first.membership.project_binding_digest,
            "owner-create",
            &sha(b"changed")
        ),
        Err(SpecialistStoreError::ReplayConflict)
    ));
    let other = fixture("p", "two", 1, 1, SpecialistState::Active);
    let mut swapped = save_bundle(&mut conn, &input(&other, None, "other-create", true)).unwrap();
    swapped.operation_id = "owner-create".into();
    conn.execute("UPDATE hive_project_specialist_operations SET receipt_json=?1 WHERE operation_id='owner-create'", [serde_json::to_vec(&swapped).unwrap()]).unwrap();
    assert!(matches!(
        lookup_owner_receipt(
            &conn,
            "p",
            &first.membership.project_binding_digest,
            "owner-create",
            &hash
        ),
        Err(SpecialistStoreError::Integrity("receipt_digest"))
    ));
    conn.execute("UPDATE hive_project_specialist_operations SET receipt_json=?1 WHERE operation_id='owner-create'", [serde_json::to_vec(&receipt).unwrap()]).unwrap();
    conn.execute(
        "UPDATE persistent_agent_revisions SET agent_json=?1 WHERE agent_id='one' AND revision=1",
        [b"tampered".as_slice()],
    )
    .unwrap();
    assert!(lookup_owner_receipt(
        &conn,
        "p",
        &first.membership.project_binding_digest,
        "owner-create",
        &hash
    )
    .is_err());
}

#[test]
fn ordinary_canonical_stores_reject_manual_specialists_but_allow_other_agents() {
    let mut conn = memory();
    let first = fixture("p", "one", 1, 1, SpecialistState::Active);
    save_bundle(&mut conn, &input(&first, None, "create", true)).unwrap();
    let second = fixture("p", "one", 2, 2, SpecialistState::Paused);
    let m = &second.membership;
    assert!(persistent_agent_registry_store::save_agent_revision(
        &conn,
        persistent_agent_registry_store::SaveAgentRevisionInput {
            id: &m.specialist_id,
            revision: m.agent.revision,
            status: "paused",
            content_hash: &m.agent.hash,
            agent_json: &second.agent_json,
            actor: "generic",
            now_ms: 11,
        }
    )
    .is_err());
    assert!(agent_role_profiles_store::save_revision(
        &conn,
        &m.profile_id,
        m.profile.revision,
        &m.profile.hash,
        &second.profile_json,
        11
    )
    .is_err());
    assert!(agent_role_profiles_store::load_all_json(&conn)
        .unwrap()
        .is_empty());
    assert!(persistent_agent_registry_store::save_reporting_history(
        &conn,
        &m.specialist_id,
        2,
        None,
        "revise",
        "generic",
        11
    )
    .is_err());
    assert!(persistent_agent_registry_store::save_goal_binding(
        &conn,
        persistent_agent_registry_store::SaveGoalBindingInput {
            agent_id: &m.specialist_id,
            goal_id: "goal",
            goal_revision: 1,
            responsibility: "reviewer",
            scope_json: None,
            binding_json: b"{}",
            now_ms: 11,
        }
    )
    .is_err());
    assert!(persistent_agent_registry_store::remove_goal_binding(
        &conn,
        &m.specialist_id,
        "goal",
        1,
        "reviewer"
    )
    .is_err());
    assert!(persistent_agent_registry_store::save_assignment(
        &conn,
        persistent_agent_registry_store::SaveAssignmentInput {
            id: "generic-assignment",
            revision: 1,
            agent_id: &m.specialist_id,
            status: "active",
            source_kind: "task",
            source_ref: "task",
            assignment_json: b"{}",
            now_ms: 11,
        }
    )
    .is_err());
    assert!(persistent_agent_registry_store::save_assignment(
        &conn,
        persistent_agent_registry_store::SaveAssignmentInput {
            id: "ordinary-assignment",
            revision: 1,
            agent_id: "ordinary-agent",
            status: "active",
            source_kind: "task",
            source_ref: "task",
            assignment_json: b"{}",
            now_ms: 11,
        }
    )
    .unwrap());
    assert_eq!(counts(&conn), [1; 7]);
    save_bundle(
        &mut conn,
        &input(&second, Some(&first.membership), "owner-edit", true),
    )
    .unwrap();
    assert_eq!(
        load_current(&conn, "p", &m.project_binding_digest, "one")
            .unwrap()
            .unwrap()
            .membership,
        *m
    );
}
