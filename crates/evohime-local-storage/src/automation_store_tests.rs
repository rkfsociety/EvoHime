use super::*;
#[test]
fn idempotency_is_durable_and_scoped() {
    let c = Connection::open_in_memory().unwrap();
    install_schema(&c).unwrap();
    let d = AutomationDefinitionRecord {
        definition_id: "d".into(),
        revision: 1,
        owner_scope: "o".into(),
        definition_json: "{}".into(),
        definition_hash: "h".into(),
    };
    insert_definition(&c, &d, 1).unwrap();
    insert_definition(
        &c,
        &AutomationDefinitionRecord {
            definition_json: "{\"replacement\":true}".into(),
            definition_hash: "replacement".into(),
            ..d.clone()
        },
        2,
    )
    .unwrap();
    assert_eq!(get_definition(&c, "d", 1, "o").unwrap().unwrap(), d);
    let r = AutomationRunRecord {
        run_id: "run".into(),
        definition_id: "d".into(),
        revision: 1,
        owner_scope: "o".into(),
        idempotency_key: "k".into(),
        payload_hash: "p".into(),
        state: "admitted".into(),
        generation: 1,
        permission_snapshot: "ps".into(),
        approval_snapshot: "as".into(),
    };
    insert_run(&c, &r, 1).unwrap();
    assert_eq!(
        find_run_by_idempotency(&c, "o", "d", 1, "k")
            .unwrap()
            .unwrap(),
        r
    );
    assert!(find_run_by_idempotency(&c, "other", "d", 1, "k")
        .unwrap()
        .is_none());
    assert!(matches!(
        admit_run(&c, &r, 2).unwrap(),
        AdmitRunResult::Existing(_)
    ));
    let mut conflict = r.clone();
    conflict.payload_hash = "different".into();
    assert!(matches!(
        admit_run(&c, &conflict, 2).unwrap(),
        AdmitRunResult::IdempotencyConflict { .. }
    ));
    let mut c = c;
    assert!(transition_run(
        &mut c,
        RunTransition {
            run_id: "run",
            from_state: "admitted",
            to_state: "queued",
            generation: 1,
            event_type: "queued",
            payload_json: "{}",
            now_ms: 2,
        },
    )
    .unwrap());
    assert!(!transition_run(
        &mut c,
        RunTransition {
            run_id: "run",
            from_state: "queued",
            to_state: "running",
            generation: 0,
            event_type: "running",
            payload_json: "{}",
            now_ms: 3,
        },
    )
    .unwrap());
    assert!(acquire_lease(&c, "run", "core-a", 1, 10, 30).unwrap());
    assert!(!acquire_lease(&c, "run", "core-b", 2, 20, 30).unwrap());
    assert!(acquire_lease(&c, "run", "core-b", 2, 40, 30).unwrap());
}

#[test]
fn schedule_cursor_is_durable_and_compare_and_swap_fenced() {
    let c = Connection::open_in_memory().unwrap();
    install_schema(&c).unwrap();
    let definition = AutomationDefinitionRecord {
        definition_id: "d".into(),
        revision: 1,
        owner_scope: "o".into(),
        definition_json: "{}".into(),
        definition_hash: "h".into(),
    };
    insert_definition(&c, &definition, 1).unwrap();
    let schedule = AutomationScheduleRecord {
        schedule_id: "s".into(),
        definition_id: "d".into(),
        revision: 1,
        owner_scope: "o".into(),
        hour: 12,
        minute: 0,
        timezone_minutes: 0,
        missed_grace_ms: 60_000,
        enabled: true,
        last_slot: None,
        preset_id: None,
        preset_revision: None,
        preset_content_hash: None,
        workspace_path: String::new(),
    };
    upsert_schedule(&c, &schedule, 1).unwrap();
    assert!(advance_schedule_slot(&c, "s", None, "slot-1", 2).unwrap());
    assert!(!advance_schedule_slot(&c, "s", None, "slot-2", 3).unwrap());
    assert!(!advance_schedule_slot(&c, "s", Some("old"), "slot-2", 3).unwrap());
    assert!(advance_schedule_slot(&c, "s", Some("slot-1"), "slot-2", 4).unwrap());
    assert_eq!(
        get_schedule(&c, "s").unwrap().unwrap().last_slot.as_deref(),
        Some("slot-2")
    );
    assert!(!upsert_schedule(
        &c,
        &AutomationScheduleRecord {
            revision: 0,
            hour: 1,
            ..schedule.clone()
        },
        5
    )
    .unwrap());
    assert_eq!(get_schedule(&c, "s").unwrap().unwrap().hour, 12);
    assert!(!upsert_schedule(
        &c,
        &AutomationScheduleRecord {
            hour: 1,
            ..schedule.clone()
        },
        6
    )
    .unwrap());
    assert_eq!(get_schedule(&c, "s").unwrap().unwrap().hour, 12);
}

#[test]
fn schedule_keeps_immutable_preset_snapshot_reference() {
    let c = Connection::open_in_memory().unwrap();
    install_schema(&c).unwrap();
    let definition = AutomationDefinitionRecord {
        definition_id: "d".into(),
        revision: 1,
        owner_scope: "o".into(),
        definition_json: "{}".into(),
        definition_hash: "h".into(),
    };
    insert_definition(&c, &definition, 1).unwrap();
    let schedule = AutomationScheduleRecord {
        schedule_id: "s".into(),
        definition_id: "d".into(),
        revision: 1,
        owner_scope: "o".into(),
        hour: 1,
        minute: 2,
        timezone_minutes: 0,
        missed_grace_ms: 1,
        enabled: true,
        last_slot: None,
        preset_id: Some("p".into()),
        preset_revision: Some(3),
        preset_content_hash: Some("hash".into()),
        workspace_path: "C:/workspace".into(),
    };
    upsert_schedule(&c, &schedule, 1).unwrap();
    let loaded = get_schedule(&c, "s").unwrap().unwrap();
    assert_eq!(loaded.preset_id.as_deref(), Some("p"));
    assert_eq!(loaded.preset_revision, Some(3));
    assert_eq!(loaded.preset_content_hash.as_deref(), Some("hash"));
    assert_eq!(loaded.workspace_path, "C:/workspace");
}

#[test]
fn archive_restore_is_atomic_checksum_verified_and_retention_bounded() {
    let mut c = Connection::open_in_memory().unwrap();
    install_schema(&c).unwrap();
    let record = AutomationRunRecord {
        run_id: "run-archive".into(),
        definition_id: "d".into(),
        revision: 1,
        owner_scope: "o".into(),
        idempotency_key: "k".into(),
        payload_hash: "p".into(),
        state: "completed".into(),
        generation: 1,
        permission_snapshot: "ps".into(),
        approval_snapshot: "as".into(),
    };
    insert_run(&c, &record, 10).unwrap();
    save_snapshot(
        &c,
        SnapshotInsert {
            snapshot_id: "snapshot-1",
            run_id: "run-archive",
            definition_revision: 1,
            generation: 1,
            event_sequence: 0,
            snapshot_json: "{}",
            checksum_sha256: "checksum",
            now_ms: 11,
        },
    )
    .unwrap();
    save_snapshot(
        &c,
        SnapshotInsert {
            snapshot_json: "{\"replacement\":true}",
            checksum_sha256: "replacement",
            now_ms: 12,
            ..SnapshotInsert {
                snapshot_id: "snapshot-1",
                run_id: "run-archive",
                definition_revision: 1,
                generation: 1,
                event_sequence: 0,
                snapshot_json: "{}",
                checksum_sha256: "checksum",
                now_ms: 11,
            }
        },
    )
    .unwrap();
    assert_eq!(
        c.query_row(
            "SELECT snapshot_json FROM automation_snapshots WHERE snapshot_id='snapshot-1'",
            [],
            |row| row.get::<_, String>(0)
        )
        .unwrap(),
        "{}"
    );
    assert!(archive_run(&mut c, "archive-1", "run-archive", 20, 100).unwrap());
    assert!(get_run(&c, "run-archive").unwrap().is_none());
    assert!(restore_archive(&mut c, "archive-1", 30).unwrap());
    assert_eq!(get_run(&c, "run-archive").unwrap().unwrap(), record);
    assert_eq!(
        c.query_row::<i64, _, _>(
            "SELECT COUNT(*) FROM automation_snapshots WHERE run_id='run-archive'",
            [],
            |row| row.get(0)
        )
        .unwrap(),
        1
    );
    assert!(!restore_archive(&mut c, "archive-1", 31).unwrap());
    assert_eq!(sweep_expired_archives(&c, 100).unwrap(), 1);
}

#[test]
fn scheduled_chat_policy_is_per_schedule_and_legacy_rows_default_to_per_run() {
    let mut c = Connection::open_in_memory().unwrap();
    install_schema(&c).unwrap();
    insert_definition(
        &c,
        &AutomationDefinitionRecord {
            definition_id: "d".into(),
            revision: 1,
            owner_scope: "C:/work".into(),
            definition_json: "{}".into(),
            definition_hash: "h".into(),
        },
        1,
    )
    .unwrap();
    let schedule = AutomationScheduleRecord {
        schedule_id: "schedule-a".into(),
        definition_id: "d".into(),
        revision: 1,
        owner_scope: "C:/work".into(),
        hour: 9,
        minute: 0,
        timezone_minutes: 0,
        missed_grace_ms: 60_000,
        enabled: true,
        last_slot: None,
        preset_id: Some("preset".into()),
        preset_revision: Some(1),
        preset_content_hash: Some("hash".into()),
        workspace_path: "C:/work".into(),
    };
    assert!(upsert_invocation_preset_schedule(&mut c, &schedule, Some("shared"), 2).unwrap());
    assert_eq!(get_schedule_chat_mode(&c, "schedule-a").unwrap(), "shared");
    let other = AutomationScheduleRecord {
        schedule_id: "schedule-b".into(),
        ..schedule.clone()
    };
    assert!(upsert_invocation_preset_schedule(&mut c, &other, Some("shared"), 3).unwrap());
    assert_eq!(get_schedule_chat_mode(&c, "schedule-b").unwrap(), "shared");
    let muted = AutomationScheduleRecord {
        enabled: false,
        ..schedule.clone()
    };
    assert!(upsert_invocation_preset_schedule(&mut c, &muted, None, 3).unwrap());
    assert_eq!(get_schedule_chat_mode(&c, "schedule-a").unwrap(), "shared");
    assert!(set_schedule_enabled(&c, "schedule-a", true, 4).unwrap());
    let claimed = get_schedule(&c, "schedule-a").unwrap().unwrap();
    assert_eq!(
        claim_schedule_slot_with_chat_mode(&mut c, &claimed, "slot-1", 5)
            .unwrap()
            .as_deref(),
        Some("shared")
    );
    assert!(
        claim_schedule_slot_with_chat_mode(&mut c, &claimed, "slot-2", 6)
            .unwrap()
            .is_none()
    );
    assert!(!upsert_invocation_preset_schedule(&mut c, &schedule, Some("new_per_run"), 6).unwrap());
    assert_eq!(get_schedule_chat_mode(&c, "schedule-a").unwrap(), "shared");
    let current = get_schedule(&c, "schedule-a").unwrap().unwrap();
    let rebound = AutomationScheduleRecord {
        owner_scope: "C:/other".into(),
        workspace_path: "C:/other".into(),
        revision: 2,
        ..current.clone()
    };
    assert!(!upsert_invocation_preset_schedule(&mut c, &rebound, Some("new_per_run"), 6).unwrap());
    let wrong_definition = AutomationScheduleRecord {
        definition_id: "other".into(),
        ..current.clone()
    };
    assert!(
        !upsert_invocation_preset_schedule(&mut c, &wrong_definition, Some("new_per_run"), 6)
            .unwrap()
    );
    let updated = AutomationScheduleRecord {
        hour: 10,
        ..current
    };
    assert!(upsert_invocation_preset_schedule(&mut c, &updated, Some("new_per_run"), 7).unwrap());
    assert_eq!(
        get_schedule_chat_mode(&c, "schedule-a").unwrap(),
        "new_per_run"
    );
    assert_eq!(get_schedule_chat_mode(&c, "schedule-b").unwrap(), "shared");

    let legacy = AutomationScheduleRecord {
        schedule_id: "legacy".into(),
        preset_id: None,
        preset_revision: None,
        preset_content_hash: None,
        ..schedule
    };
    assert!(upsert_schedule(&c, &legacy, 5).unwrap());
    assert_eq!(get_schedule_chat_mode(&c, "legacy").unwrap(), "new_per_run");
}

#[test]
fn schema_193_upgrade_preserves_legacy_schedule_and_installs_policy_before_prepared_open() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("schedule-upgrade.db");
    let backup = path.with_extension("db.bak");
    let schedule = AutomationScheduleRecord {
        schedule_id: "legacy-windows".into(),
        definition_id: "d".into(),
        revision: 1,
        owner_scope: "C:/work".into(),
        hour: 9,
        minute: 0,
        timezone_minutes: 0,
        missed_grace_ms: 60_000,
        enabled: true,
        last_slot: Some("old-slot".into()),
        preset_id: Some("p".into()),
        preset_revision: Some(1),
        preset_content_hash: Some("hash".into()),
        workspace_path: "C:/work".into(),
    };
    {
        let database = crate::LocalDatabase::open(&path).unwrap();
        assert_eq!(database.schema_version().unwrap(), crate::SCHEMA_VERSION);
        insert_definition(
            database.connection(),
            &AutomationDefinitionRecord {
                definition_id: "d".into(),
                revision: 1,
                owner_scope: "C:/work".into(),
                definition_json: "{}".into(),
                definition_hash: "hash".into(),
            },
            1,
        )
        .unwrap();
        assert!(upsert_schedule(database.connection(), &schedule, 2).unwrap());
    }
    {
        let conn = Connection::open(&path).unwrap();
        conn.execute_batch("PRAGMA journal_mode=DELETE; DROP TABLE automation_scheduled_workflow_links; DROP TABLE automation_schedule_chat_policies; PRAGMA user_version=192;").unwrap();
        assert!(get_schedule_chat_mode(&conn, &schedule.schedule_id).is_err());
    }
    assert!(crate::LocalDatabase::open_prepared(&path).is_err());
    let mut database = crate::LocalDatabase::open(&path).unwrap();
    assert_eq!(database.schema_version().unwrap(), 193);
    assert_eq!(
        get_schedule(database.connection(), &schedule.schedule_id).unwrap(),
        Some(schedule.clone())
    );
    assert_eq!(
        get_schedule_chat_mode(database.connection(), &schedule.schedule_id).unwrap(),
        "new_per_run"
    );
    assert!(backup.exists());
    let before =
        Connection::open_with_flags(&backup, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
    assert_eq!(
        before
            .query_row("PRAGMA user_version", [], |row| row.get::<_, u32>(0))
            .unwrap(),
        192
    );
    assert_eq!(
        get_schedule(&before, &schedule.schedule_id).unwrap(),
        Some(schedule.clone())
    );
    assert!(upsert_invocation_preset_schedule(
        database.connection_mut(),
        &schedule,
        Some("shared"),
        3
    )
    .unwrap());
    drop(database);
    let prepared = crate::LocalDatabase::open_prepared(&path).unwrap();
    assert_eq!(
        get_schedule_chat_mode(prepared.connection(), &schedule.schedule_id).unwrap(),
        "shared"
    );
    assert_eq!(
        get_schedule(prepared.connection(), &schedule.schedule_id)
            .unwrap()
            .unwrap()
            .last_slot
            .as_deref(),
        Some("old-slot")
    );
}

#[test]
fn schedule_policy_storage_failure_does_not_consume_slot() {
    let mut conn = Connection::open_in_memory().unwrap();
    install_schema(&conn).unwrap();
    let schedule = AutomationScheduleRecord {
        schedule_id: "s".into(),
        definition_id: "d".into(),
        revision: 1,
        owner_scope: "C:/work".into(),
        hour: 9,
        minute: 0,
        timezone_minutes: 0,
        missed_grace_ms: 60_000,
        enabled: true,
        last_slot: None,
        preset_id: Some("p".into()),
        preset_revision: Some(1),
        preset_content_hash: Some("hash".into()),
        workspace_path: "C:/work".into(),
    };
    insert_definition(
        &conn,
        &AutomationDefinitionRecord {
            definition_id: "d".into(),
            revision: 1,
            owner_scope: "C:/work".into(),
            definition_json: "{}".into(),
            definition_hash: "hash".into(),
        },
        1,
    )
    .unwrap();
    assert!(upsert_invocation_preset_schedule(&mut conn, &schedule, Some("shared"), 2).unwrap());
    conn.execute_batch("DROP TABLE automation_schedule_chat_policies;")
        .unwrap();
    assert!(claim_schedule_slot_with_chat_mode(&mut conn, &schedule, "slot-a", 3).is_err());
    assert_eq!(
        get_schedule(&conn, &schedule.schedule_id)
            .unwrap()
            .unwrap()
            .last_slot,
        None
    );
}
