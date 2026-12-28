use super::*;
use evohime_model_provenance::{
    ContextProjection, ModelMessage, ModelParameters, ProjectionEntry, RequestKind, SourceRef,
    ToolSchema,
};

fn db() -> Connection {
    let db = Connection::open_in_memory().unwrap();
    db.execute_batch(
        "CREATE TABLE context_ledger(id TEXT PRIMARY KEY, context_ledger_hash TEXT NOT NULL)",
    )
    .unwrap();
    install_schema(&db).unwrap();
    db
}
fn envelope() -> ModelRequestEnvelopeV1 {
    let mut projection = ContextProjection {
        ledger_id: "l".into(),
        context_ledger_hash: "a".repeat(64),
        entries: vec![ProjectionEntry {
            projection_entry_id: "m".into(),
            operation: "include".into(),
            source_refs: vec![],
            block_ref_id: Some("b".into()),
            drop_reason: None,
        }],
        context_projection_hash: String::new(),
    };
    projection.context_projection_hash = projection.compute_hash().unwrap();
    ModelRequestEnvelopeV1 {
        version: 1,
        request_id: Uuid::now_v7().to_string(),
        logical_request_id: "logical".into(),
        attempt: 1,
        parent_request_id: None,
        ledger_id: "l".into(),
        request_kind: RequestKind::Agent,
        provider: "mock".into(),
        model: "m".into(),
        route_snapshot_hash: "b".repeat(64),
        policy_snapshot_hash: "c".repeat(64),
        route_policy_hash_shared: false,
        system_prompt: "system".into(),
        omitted_system_prompt_hash: None,
        messages: vec![ModelMessage {
            role: "user".into(),
            content: "hello".into(),
            omitted_content_hash: None,
        }],
        tools: vec![ToolSchema {
            name: "tool".into(),
            description: "tool".into(),
            input_schema: serde_json::json!({"type":"object"}),
        }],
        model_parameters: ModelParameters {
            temperature: None,
            top_p: None,
            max_output_tokens: Some(10),
            reasoning_mode: None,
            provider_options: Default::default(),
        },
        context_projection: projection,
        previous_request_hash: None,
    }
}

#[test]
fn commit_is_idempotent_and_deduplicates_blocks() {
    let db = db();
    db.execute(
        "INSERT INTO context_ledger VALUES('l',?1)",
        ["a".repeat(64)],
    )
    .unwrap();
    let repo = ModelProvenanceRepository::new(&db);
    let one = envelope();
    let first = repo
        .commit_envelope(&one, CommitMode::FullForDispatch)
        .unwrap();
    let second = repo
        .commit_envelope(&one, CommitMode::FullForDispatch)
        .unwrap();
    assert_eq!(first, second);
    assert!(!String::from_utf8_lossy(&first.envelope_blob).contains("hello"));
    assert!(!String::from_utf8_lossy(&first.envelope_blob).contains("\\\"content\\\""));
    assert_eq!(
        db.query_row("SELECT COUNT(*) FROM model_request_blocks", [], |r| r
            .get::<_, i64>(0))
            .unwrap(),
        3
    );
}

#[test]
fn latest_logical_attempt_and_response_can_resume_memory_extraction() {
    let db = db();
    db.execute(
        "INSERT INTO context_ledger VALUES('l',?1)",
        ["a".repeat(64)],
    )
    .unwrap();
    let repo = ModelProvenanceRepository::new(&db);
    let first_envelope = envelope();
    let first = repo
        .commit_envelope(&first_envelope, CommitMode::FullForDispatch)
        .unwrap();
    let mut retry_envelope = first_envelope;
    retry_envelope.request_id = Uuid::now_v7().to_string();
    retry_envelope.attempt = 2;
    retry_envelope.parent_request_id = Some(first.request_id.clone());
    retry_envelope.previous_request_hash = first.envelope_hash.clone();
    let retry = repo
        .commit_envelope(&retry_envelope, CommitMode::FullForDispatch)
        .unwrap();
    repo.insert_response(&ModelResponseRecord {
        response_id: "memory-extraction-response".into(),
        request_id: retry.request_id.clone(),
        status: "complete".into(),
        output: Some("bounded extractor output".into()),
        output_hash: None,
        finish_reason: Some("stop".into()),
        started_at: 1,
        completed_at: Some(2),
    })
    .unwrap();

    let latest = repo
        .latest_for_logical_request(&retry.logical_request_id)
        .unwrap()
        .expect("latest request exists");
    let response = repo
        .get_response_for_request(&retry.request_id)
        .unwrap()
        .expect("durable response exists");

    assert_eq!(latest.request_id, retry.request_id);
    assert_eq!(latest.attempt, 2);
    assert_eq!(latest.parent_request_id, Some(first.request_id));
    assert_eq!(response.response_id, "memory-extraction-response");
    assert_eq!(response.output.as_deref(), Some("bounded extractor output"));
    assert!(repo
        .get_response_for_request("missing-request")
        .unwrap()
        .is_none());
}

#[test]
fn full_commit_accepts_nested_provenance_source_refs() {
    let db = db();
    db.execute(
        "INSERT INTO context_ledger VALUES('l',?1)",
        ["a".repeat(64)],
    )
    .unwrap();
    let mut request = envelope();
    request.context_projection.entries[0]
        .source_refs
        .push(SourceRef {
            source_ref_id: "source-ref".into(),
            source_kind: "workspace_file".into(),
            source_id: "README.md".into(),
            source_version: Some("workspace-v1".into()),
            classification: "internal".into(),
        });
    request.context_projection.context_projection_hash =
        request.context_projection.compute_hash().unwrap();

    ModelProvenanceRepository::new(&db)
        .commit_envelope(&request, CommitMode::FullForDispatch)
        .expect("model provenance depth limit must allow source references");
}

#[test]
fn workspace_evidence_allows_the_same_source_in_different_requests() {
    let db = db();
    db.execute(
        "INSERT INTO context_ledger VALUES('l',?1)",
        ["a".repeat(64)],
    )
    .unwrap();
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("evidence.txt");
    std::fs::write(&path, "shared evidence").unwrap();
    let mut first = envelope();
    first.context_projection.entries[0]
        .source_refs
        .push(SourceRef {
            source_ref_id: "workspace:shared".into(),
            source_kind: "workspace_file".into(),
            source_id: "evidence.txt".into(),
            source_version: Some("workspace-v1".into()),
            classification: "internal".into(),
        });
    first.context_projection.context_projection_hash =
        first.context_projection.compute_hash().unwrap();
    let mut second = first.clone();
    second.request_id = Uuid::now_v7().to_string();
    second.logical_request_id = "second".into();
    let repo = ModelProvenanceRepository::new(&db);
    for request in [&first, &second] {
        repo.commit_envelope(request, CommitMode::FullForDispatch)
            .unwrap();
        repo.capture_workspace_evidence(
            &request.request_id,
            "workspace:shared",
            &path,
            "workspace-v1",
        )
        .unwrap();
    }
    let (references, distinct_ids, refcount): (i64, i64, i64) = db.query_row(
        "SELECT COUNT(*), COUNT(DISTINCT block_ref_id), (SELECT refcount FROM model_request_blocks WHERE content_hash=?1) FROM model_request_block_refs WHERE role='evidence'",
        [hash_bytes_bytes(b"shared evidence")],
        |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
    ).unwrap();
    assert_eq!((references, distinct_ids, refcount), (2, 2, 2));
}

#[test]
fn versioned_workspace_evidence_survives_an_edit_without_changing_history() {
    let db = db();
    db.execute(
        "INSERT INTO context_ledger VALUES('l',?1)",
        ["a".repeat(64)],
    )
    .unwrap();
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("evidence.txt");
    std::fs::write(&path, "original evidence").unwrap();
    let version = hash_bytes_bytes(b"original evidence");
    let mut first = envelope();
    first.context_projection.entries[0]
        .source_refs
        .push(SourceRef {
            source_ref_id: "rag:query:chunk".into(),
            source_kind: "workspace_file".into(),
            source_id: "evidence.txt".into(),
            source_version: Some(version.clone()),
            classification: "document".into(),
        });
    first.context_projection.context_projection_hash =
        first.context_projection.compute_hash().unwrap();
    let mut second = first.clone();
    second.request_id = Uuid::now_v7().to_string();
    second.logical_request_id = "after-edit".into();
    let repo = ModelProvenanceRepository::new(&db);
    repo.commit_envelope(&first, CommitMode::FullForDispatch)
        .unwrap();
    repo.capture_workspace_evidence(&first.request_id, "rag:query:chunk", &path, &version)
        .unwrap();
    std::fs::write(&path, "edited evidence").unwrap();
    repo.commit_envelope(&second, CommitMode::FullForDispatch)
        .unwrap();
    assert_eq!(
        repo.capture_workspace_evidence(&second.request_id, "rag:query:chunk", &path, &version)
            .unwrap(),
        version
    );
    let (bytes, count): (Vec<u8>, i64) = db
        .query_row(
            "SELECT bytes, refcount FROM model_request_blocks WHERE content_hash=?1",
            [&version],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    assert_eq!(bytes.as_slice(), b"original evidence");
    assert_eq!(count, 2);
    let mut third = second.clone();
    third.request_id = Uuid::now_v7().to_string();
    third.logical_request_id = "unrelated-query".into();
    third.context_projection.entries[0]
        .source_refs
        .last_mut()
        .unwrap()
        .source_ref_id = "rag:other:chunk".into();
    third.context_projection.context_projection_hash =
        third.context_projection.compute_hash().unwrap();
    repo.commit_envelope(&third, CommitMode::FullForDispatch)
        .unwrap();
    assert!(matches!(
        repo.capture_workspace_evidence(&third.request_id, "rag:other:chunk", &path, &version),
        Err(ModelProvenanceError::Contract(
            ProvenanceError::SourceChanged
        ))
    ));
}

#[test]
fn repeated_source_refs_are_scoped_to_each_request() {
    let db = db();
    db.execute(
        "INSERT INTO context_ledger VALUES('l',?1)",
        ["a".repeat(64)],
    )
    .unwrap();
    let mut first = envelope();
    first.logical_request_id = "logical-first".into();
    first.context_projection.entries[0]
        .source_refs
        .push(SourceRef {
            source_ref_id: "instruction:workspace".into(),
            source_kind: "project_instruction".into(),
            source_id: "workspace".into(),
            source_version: Some("v1".into()),
            classification: "internal".into(),
        });
    first.context_projection.context_projection_hash =
        first.context_projection.compute_hash().unwrap();
    let mut second = first.clone();
    second.request_id = Uuid::now_v7().to_string();
    second.logical_request_id = "logical-second".into();

    let repo = ModelProvenanceRepository::new(&db);
    repo.commit_envelope(&first, CommitMode::FullForDispatch)
        .unwrap();
    repo.commit_envelope(&second, CommitMode::FullForDispatch)
        .expect("the same stable source reference may be reused by another request");

    assert_eq!(
        MODEL_PROVENANCE_SCHEMA_VERSION, 4,
        "schema constant must match the installed migration"
    );
    assert_eq!(
            db.query_row(
                "SELECT COUNT(*) FROM model_request_sources WHERE source_ref_id='instruction:workspace'",
                [],
                |row| row.get::<_, i64>(0),
            )
            .unwrap(),
            2
        );
}

#[test]
fn migrates_legacy_global_source_ref_uniqueness() {
    let db = Connection::open_in_memory().unwrap();
    db.execute_batch(
            "PRAGMA foreign_keys=OFF;
             CREATE TABLE model_provenance_meta(id INTEGER PRIMARY KEY CHECK(id=1), schema_version INTEGER NOT NULL);
             INSERT INTO model_provenance_meta VALUES(1,2);
             CREATE TABLE model_requests (
               request_id TEXT PRIMARY KEY, logical_request_id TEXT NOT NULL, attempt INTEGER NOT NULL CHECK(attempt > 0),
               parent_request_id TEXT, previous_request_hash TEXT, request_kind TEXT NOT NULL, ledger_id TEXT NOT NULL,
               provider TEXT NOT NULL, model TEXT NOT NULL, envelope_version INTEGER NOT NULL,
               payload_mode TEXT NOT NULL CHECK(payload_mode IN ('full','hash_only')), envelope_hash TEXT,
               envelope_blob BLOB NOT NULL, context_projection_hash TEXT NOT NULL, route_snapshot_hash TEXT NOT NULL,
               policy_snapshot_hash TEXT NOT NULL, route_policy_hash_shared INTEGER NOT NULL CHECK(route_policy_hash_shared IN (0,1)),
               status TEXT NOT NULL CHECK(status IN ('active','completed','failed','interrupted','unknown_outcome','redacted','retention_pruned')),
               dispatch_at INTEGER, completed_at INTEGER, UNIQUE(logical_request_id, attempt),
               CHECK((payload_mode='full' AND envelope_hash IS NOT NULL) OR (payload_mode='hash_only' AND envelope_hash IS NULL)),
               CHECK((attempt=1 AND parent_request_id IS NULL AND previous_request_hash IS NULL) OR (attempt>1 AND parent_request_id IS NOT NULL AND previous_request_hash IS NOT NULL))
             );
             INSERT INTO model_requests(request_id,logical_request_id,attempt,request_kind,ledger_id,provider,model,envelope_version,payload_mode,envelope_hash,envelope_blob,context_projection_hash,route_snapshot_hash,policy_snapshot_hash,route_policy_hash_shared,status)
               VALUES('legacy-request','legacy-logical',1,'agent','legacy-ledger','mock','m',1,'full','hash',X'00','a','b','c',0,'active');
             CREATE TABLE model_request_sources (
               request_id TEXT NOT NULL REFERENCES model_requests(request_id), ordinal INTEGER NOT NULL,
               source_ref_id TEXT NOT NULL UNIQUE, source_kind TEXT NOT NULL, source_id TEXT NOT NULL,
               source_version TEXT, source_hash TEXT, PRIMARY KEY(request_id, ordinal)
             );
             INSERT INTO model_request_sources VALUES('legacy-request',0,'instruction:workspace','project_instruction','workspace','v1',NULL);",
        )
        .unwrap();

    install_schema(&db).unwrap();

    assert_eq!(
        db.query_row(
            "SELECT schema_version FROM model_provenance_meta WHERE id=1",
            [],
            |row| row.get::<_, i64>(0),
        )
        .unwrap(),
        4
    );
    assert_eq!(
        db.query_row(
            "SELECT source_ref_id FROM model_request_sources WHERE request_id='legacy-request'",
            [],
            |row| row.get::<_, String>(0),
        )
        .unwrap(),
        "instruction:workspace"
    );
    let unbound: Option<String> = db
        .query_row(
            "SELECT dispatch_scope FROM model_requests WHERE request_id='legacy-request'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(
        unbound, None,
        "old evidence must not be assigned a guessed scope"
    );
    install_schema(&db).unwrap();
    let source_sql: String = db
        .query_row(
            "SELECT sql FROM sqlite_master WHERE type='table' AND name='model_request_sources'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert!(!source_sql
        .to_ascii_lowercase()
        .contains("source_ref_id text not null unique"));
}

#[test]
fn failed_lineage_does_not_leave_rows() {
    let db = db();
    db.execute(
        "INSERT INTO context_ledger VALUES('l',?1)",
        ["a".repeat(64)],
    )
    .unwrap();
    let repo = ModelProvenanceRepository::new(&db);
    let mut one = envelope();
    one.attempt = 2;
    one.parent_request_id = Some("missing".into());
    one.previous_request_hash = Some("d".repeat(64));
    assert!(repo
        .commit_envelope(&one, CommitMode::FullForDispatch)
        .is_err());
    assert_eq!(
        db.query_row("SELECT COUNT(*) FROM model_requests", [], |r| r
            .get::<_, i64>(0))
            .unwrap(),
        0
    );
}

#[test]
fn dispatch_windows_count_attempts_and_return_oldest_timestamp() {
    let db = db();
    db.execute(
        "INSERT INTO context_ledger VALUES('l',?1)",
        ["a".repeat(64)],
    )
    .unwrap();
    let repo = ModelProvenanceRepository::new(&db);
    for (index, at) in [(1, 100_000_i64), (2, 205_000), (3, 250_000), (4, 300_000)] {
        let mut request = envelope();
        request.request_id = format!("request-{index}");
        request.logical_request_id = format!("logical-{index}");
        let record = repo
            .commit_envelope(&request, CommitMode::FullForDispatch)
            .unwrap();
        repo.mark_dispatch(&record.request_id, at).unwrap();
    }

    let counts = repo
        .dispatch_windows("mock", "m", 260_000, 60_000, 3_600_000, 86_400_000)
        .unwrap();
    assert_eq!(counts.last_minute, 2);
    assert_eq!(counts.oldest_minute_ms, Some(205_000));
    assert_eq!(counts.last_hour, 3);
    assert_eq!(counts.oldest_hour_ms, Some(100_000));
    assert_eq!(counts.last_4_hours, 3);
    assert_eq!(counts.oldest_4_hours_ms, Some(100_000));
    assert_eq!(counts.last_day, 3);
    assert_eq!(counts.oldest_day_ms, Some(100_000));
}

#[test]
fn scoped_dispatch_marks_isolate_traffic_provider_route_profile_and_model() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("scope.sqlite");
    let db = Connection::open(&path).unwrap();
    db.execute_batch(
        "CREATE TABLE context_ledger(id TEXT PRIMARY KEY, context_ledger_hash TEXT NOT NULL)",
    )
    .unwrap();
    db.execute(
        "INSERT INTO context_ledger VALUES('l',?1)",
        ["a".repeat(64)],
    )
    .unwrap();
    install_schema(&db).unwrap();
    let chat = ScopedDispatchBinding {
        scope: DispatchTrafficScope::Chat,
        provider: "literouter",
        route: "named-route",
        profile: None,
        model: "selected:model",
    };
    let hive = ScopedDispatchBinding {
        scope: DispatchTrafficScope::Hive,
        ..chat
    };
    {
        let repo = ModelProvenanceRepository::new(&db);
        for (index, binding, time) in [
            (0, chat, 205_000),
            (1, chat, 250_000),
            (2, hive, 240_000),
            (
                3,
                ScopedDispatchBinding {
                    route: "other-route",
                    ..chat
                },
                250_000,
            ),
            (
                4,
                ScopedDispatchBinding {
                    profile: Some("custom"),
                    ..chat
                },
                250_000,
            ),
            (
                5,
                ScopedDispatchBinding {
                    model: "other:model",
                    ..chat
                },
                250_000,
            ),
            (
                6,
                ScopedDispatchBinding {
                    provider: "openai_compatible",
                    ..chat
                },
                250_000,
            ),
        ] {
            let mut request = envelope();
            request.request_id = format!("request-scoped-{index}");
            request.logical_request_id = format!("logical-scoped-{index}");
            repo.commit_envelope(&request, CommitMode::FullForDispatch)
                .unwrap();
            repo.mark_scoped_dispatch(&request.request_id, time, binding)
                .unwrap();
            assert!(
                repo.mark_scoped_dispatch(&request.request_id, time, hive)
                    .is_err(),
                "a second marker must not overwrite identity"
            );
        }
        let mut legacy = envelope();
        legacy.request_id = "legacy-marked".into();
        legacy.logical_request_id = "legacy-logical-marked".into();
        repo.commit_envelope(&legacy, CommitMode::FullForDispatch)
            .unwrap();
        repo.mark_dispatch(&legacy.request_id, 255_000).unwrap();
        let mut invalid = envelope();
        invalid.request_id = "invalid-marker".into();
        invalid.logical_request_id = "invalid-marker-logical".into();
        repo.commit_envelope(&invalid, CommitMode::FullForDispatch)
            .unwrap();
        assert!(repo
            .mark_scoped_dispatch(
                &invalid.request_id,
                255_000,
                ScopedDispatchBinding {
                    route: "https://provider.test/?key=secret",
                    ..chat
                }
            )
            .is_err());
        assert_eq!(
            repo.get(&invalid.request_id).unwrap().unwrap().dispatch_at,
            None
        );
    }
    drop(db);
    let reopened = Connection::open(&path).unwrap();
    install_schema(&reopened).unwrap();
    let repo = ModelProvenanceRepository::new(&reopened);
    let chat_counts = repo.scoped_dispatch_windows(chat, 260_000).unwrap();
    assert_eq!(chat_counts.last_minute, 2);
    assert_eq!(chat_counts.oldest_minute_ms, Some(205_000));
    assert_eq!(chat_counts.last_hour, 2);
    assert_eq!(chat_counts.last_4_hours, 2);
    assert_eq!(chat_counts.last_day, 2);
    assert_eq!(
        repo.scoped_dispatch_windows(hive, 260_000)
            .unwrap()
            .last_minute,
        1
    );
    // Existing provider/model window callers still see the legacy planned
    // envelope identity; no existing cap or quota semantics were replaced.
    assert_eq!(
        repo.dispatch_windows("mock", "m", 260_000, 60_000, 3_600_000, 86_400_000)
            .unwrap()
            .last_minute,
        8
    );
}

#[test]
fn dispatch_windows_with_empty_model_aggregates_all_models_of_provider() {
    let db = db();
    db.execute(
        "INSERT INTO context_ledger VALUES('l',?1)",
        ["a".repeat(64)],
    )
    .unwrap();
    let repo = ModelProvenanceRepository::new(&db);
    for (index, provider, model, at) in [
        (
            1,
            "literouter",
            "deepseek-v4.1-flash-1017:free",
            210_000_i64,
        ),
        (2, "literouter", "glm-5.3-flash-cheap:free", 240_000),
        (3, "openai_compatible", "gpt-6-luna", 250_000),
    ] {
        let mut request = envelope();
        request.request_id = format!("req-{index}");
        request.logical_request_id = format!("log-{index}");
        request.provider = provider.into();
        request.model = model.into();
        let record = repo
            .commit_envelope(&request, CommitMode::FullForDispatch)
            .unwrap();
        repo.mark_dispatch(&record.request_id, at).unwrap();
    }

    let provider_counts = repo
        .dispatch_windows("literouter", "", 260_000, 60_000, 3_600_000, 86_400_000)
        .unwrap();
    assert_eq!(provider_counts.last_minute, 2);
    assert_eq!(provider_counts.oldest_minute_ms, Some(210_000));

    let single_model_counts = repo
        .dispatch_windows(
            "literouter",
            "deepseek-v4.1-flash-1017:free",
            260_000,
            60_000,
            3_600_000,
            86_400_000,
        )
        .unwrap();
    assert_eq!(single_model_counts.last_minute, 1);
}

#[test]
fn current_dispatch_schema_needs_no_write_slot() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("current-dispatch.sqlite");
    let writer = Connection::open(&path).unwrap();
    writer.pragma_update(None, "journal_mode", "WAL").unwrap();
    writer
        .execute_batch(
            "CREATE TABLE context_ledger(id TEXT PRIMARY KEY, context_ledger_hash TEXT NOT NULL)",
        )
        .unwrap();
    install_schema(&writer).unwrap();
    let reader = Connection::open(&path).unwrap();
    reader.busy_timeout(std::time::Duration::ZERO).unwrap();

    // Hold the real writer slot. A schema check on a current database must
    // succeed without any read-to-write upgrade or lock retry.
    let tx = Transaction::new_unchecked(&writer, TransactionBehavior::Immediate).unwrap();
    install_scoped_dispatch_schema(&reader).unwrap();
    assert!(scoped_dispatch_schema_is_current(&reader).unwrap());
    tx.rollback().unwrap();
}

#[test]
fn concurrent_scoped_dispatch_migration_is_serialized_and_idempotent() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("legacy-dispatch.sqlite");
    let legacy = Connection::open(&path).unwrap();
    legacy.pragma_update(None, "journal_mode", "WAL").unwrap();
    legacy
        .execute_batch(
            "CREATE TABLE model_provenance_meta (id INTEGER PRIMARY KEY, schema_version INTEGER NOT NULL);
             INSERT INTO model_provenance_meta VALUES (1, 3);
             CREATE TABLE model_requests (request_id TEXT PRIMARY KEY, dispatch_at INTEGER);
             INSERT INTO model_requests VALUES ('legacy', 123);",
        )
        .unwrap();
    drop(legacy);

    let barrier = std::sync::Arc::new(std::sync::Barrier::new(4));
    let handles: Vec<_> = (0..4)
        .map(|_| {
            let path = path.clone();
            let barrier = barrier.clone();
            std::thread::spawn(move || {
                let db = Connection::open(&path).unwrap();
                barrier.wait();
                install_scoped_dispatch_schema(&db).unwrap();
                assert!(scoped_dispatch_schema_is_current(&db).unwrap());
            })
        })
        .collect();
    for handle in handles {
        handle.join().unwrap();
    }
    let db = Connection::open(&path).unwrap();
    let (at, scope): (i64, Option<String>) = db
        .query_row(
            "SELECT dispatch_at, dispatch_scope FROM model_requests WHERE request_id='legacy'",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    assert_eq!((at, scope), (123, None));
    assert!(scoped_dispatch_schema_is_current(&db).unwrap());
    install_scoped_dispatch_schema(&db).unwrap();
}

#[test]
fn exact_receipt_link_skips_unexecuted_same_name_intents_and_preserves_attempts() {
    use evohime_receipts::runtime::{
        ActionRequest, PolicyDecision, PrepareOutcome, ReceiptRuntime, ReceiptSigner, RuntimeError,
    };

    // The signing stand-in mirrors the receipt runtime's deterministic test signer;
    // this fixture tests durable attribution, not Ed25519 verification.
    struct Signer;
    impl ReceiptSigner for Signer {
        fn key_id(&self) -> std::result::Result<String, RuntimeError> {
            Ok("test-key".into())
        }
        fn sign_payload_hash(&self, hash: &str) -> std::result::Result<String, RuntimeError> {
            Ok(hash.to_owned())
        }
    }

    let mut db = db();
    db.execute_batch(
        "ALTER TABLE context_ledger ADD COLUMN task_id TEXT NOT NULL DEFAULT 'task-1'",
    )
    .unwrap();
    db.execute(
        "INSERT INTO context_ledger(id,context_ledger_hash) VALUES('l',?1)",
        ["a".repeat(64)],
    )
    .unwrap();
    let (prior, skipped, actual) = {
        let repo = ModelProvenanceRepository::new(&db);
        let mut request = envelope();
        request.logical_request_id = "task-1:request".into();
        let first = repo
            .commit_envelope(&request, CommitMode::FullForDispatch)
            .unwrap();
        request.request_id = Uuid::now_v7().to_string();
        request.attempt = 2;
        request.parent_request_id = Some(first.request_id.clone());
        request.previous_request_hash = first.envelope_hash.clone();
        let retry = repo
            .commit_envelope(&request, CommitMode::FullForDispatch)
            .unwrap();
        for (request, response_id) in [(&first, "response-1"), (&retry, "response-2")] {
            repo.insert_response(&ModelResponseRecord {
                response_id: response_id.into(),
                request_id: request.request_id.clone(),
                status: "complete".into(),
                output: None,
                output_hash: None,
                finish_reason: None,
                started_at: 1,
                completed_at: Some(2),
            })
            .unwrap();
            db.execute(
                "UPDATE model_requests SET status='completed' WHERE request_id=?1",
                [&request.request_id],
            )
            .unwrap();
        }
        let make =
            |request: &ModelRequestRecord, id: &str, response: &str, ordinal: u32, path: &str| {
                ToolIntentRecord {
                    intent_id: id.into(),
                    origin_request_id: request.request_id.clone(),
                    origin_request_envelope_hash: request.envelope_hash.clone().unwrap(),
                    response_id: Some(response.into()),
                    ordinal,
                    origin_kind: "assistant_response".into(),
                    tool_name: "tool".into(),
                    tool_args_hash: evohime_model_provenance::canonical_args_hash(
                        &serde_json::json!({"path":path}),
                    )
                    .unwrap(),
                    state: "planned".into(),
                }
            };
        let prior = make(&first, "prior-intent", "response-1", 0, "prior.txt");
        let skipped = make(&retry, "skipped-intent", "response-2", 0, "skipped.txt");
        let actual = make(&retry, "actual-intent", "response-2", 1, "actual.txt");
        for intent in [&prior, &skipped, &actual] {
            repo.insert_tool_intent(intent).unwrap();
        }
        (prior, skipped, actual)
    };

    // Only the second call in the retry batch returns a signed terminal receipt.
    // The first same-name intent may have returned unsampled or failed preflight.
    let make_receipt = |db: &mut Connection, path: &str, approved: bool| {
        let signer = Signer;
        let mut runtime = ReceiptRuntime::new(db, &signer).unwrap();
        let mut request = ActionRequest {
            action_id: Uuid::now_v7(),
            task_id: "task-1".into(),
            run_id: "task-1".into(),
            tool_name: "tool".into(),
            policy_id: "policy-v1".into(),
            normalized_scope: "workspace".into(),
            input: serde_json::json!({"path":path}),
            policy_decision: if approved {
                PolicyDecision::ApprovalRequired
            } else {
                PolicyDecision::Allow
            },
            approval_id: None,
            parent_approval_ref: None,
            preview: "read file".into(),
        };
        let prepared = runtime.prepare(request.clone()).unwrap();
        if approved {
            let PrepareOutcome::ApprovalRequired { approval_id, .. } = prepared else {
                panic!("expected approval intent");
            };
            runtime.grant_approval(approval_id).unwrap();
            request.approval_id = Some(approval_id);
            runtime
                .claim_approval_checked(&request, approval_id, |_| true)
                .unwrap();
        }
        runtime.mark_started(request.action_id).unwrap();
        runtime.mark_returned(request.action_id).unwrap();
        let hash = runtime
            .complete(&request, "succeeded", &"a".repeat(64), None)
            .unwrap();
        (request, hash)
    };
    let (prior_action, prior_hash) = make_receipt(&mut db, "prior.txt", false);
    let (action, hash) = make_receipt(&mut db, "actual.txt", true);
    let (other_action, other_hash) = make_receipt(&mut db, "actual.txt", false);
    let repo = ModelProvenanceRepository::new(&db);
    // Wrong same-name intent must fail before either identity has been linked.
    assert!(matches!(
        repo.link_tool_receipt(&skipped, &action, &hash),
        Err(ModelProvenanceError::Contract(
            ProvenanceError::ToolLinkageMismatch
        ))
    ));
    // A caller cannot provide the skipped input while reusing the actual action ID.
    let mut wrong_input = action.clone();
    wrong_input.input = serde_json::json!({"path":"skipped.txt"});
    assert!(matches!(
        repo.link_tool_receipt(&skipped, &wrong_input, &hash),
        Err(ModelProvenanceError::Contract(
            ProvenanceError::ToolLinkageMismatch
        ))
    ));
    let count: i64 = db
        .query_row(
            "SELECT COUNT(*) FROM tool_intent_receipt_links",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(count, 0);
    repo.link_tool_receipt(&prior, &prior_action, &prior_hash)
        .unwrap();
    repo.link_tool_receipt(&actual, &action, &hash).unwrap();
    repo.link_tool_receipt(&actual, &action, &hash).unwrap();
    assert!(matches!(
        repo.link_tool_receipt(&skipped, &action, &hash),
        Err(ModelProvenanceError::Contract(
            ProvenanceError::ToolLinkageMismatch
        ))
    ));
    assert!(matches!(
        repo.link_tool_receipt(&actual, &other_action, &other_hash),
        Err(ModelProvenanceError::Contract(
            ProvenanceError::ToolLinkageMismatch
        ))
    ));
    let mut missing = actual.clone();
    missing.intent_id = "missing".into();
    assert!(repo.link_tool_receipt(&missing, &action, &hash).is_err());
    let mut wrong_response = actual.clone();
    wrong_response.response_id = prior.response_id.clone();
    assert!(repo
        .link_tool_receipt(&wrong_response, &action, &hash)
        .is_err());
    let mut wrong_task = action.clone();
    wrong_task.task_id = "different-task".into();
    assert!(repo.link_tool_receipt(&actual, &wrong_task, &hash).is_err());
    assert!(repo
        .link_tool_receipt(&actual, &action, &prior_hash)
        .is_err());
    let pairs = db
        .prepare("SELECT intent_id,action_id FROM tool_intent_receipt_links ORDER BY intent_id")
        .unwrap()
        .query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })
        .unwrap()
        .collect::<std::result::Result<Vec<_>, _>>()
        .unwrap();
    assert_eq!(
        pairs,
        vec![
            (actual.intent_id.clone(), action.action_id.to_string()),
            (prior.intent_id.clone(), prior_action.action_id.to_string())
        ]
    );
    db.execute(
        "UPDATE model_requests SET status='redacted' WHERE request_id=?1",
        [&actual.origin_request_id],
    )
    .unwrap();
    assert!(repo.link_tool_receipt(&actual, &action, &hash).is_err());
}
