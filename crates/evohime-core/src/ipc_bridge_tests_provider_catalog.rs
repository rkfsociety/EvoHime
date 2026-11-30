use super::*;

use crate::free_provider_reliability_routing::{
    CatalogFailureCode, ProviderCatalogSnapshot, ProviderCatalogState, ProviderProfile,
};
use evohime_model_gateway::{ModelGatewayConfig, ModelRouteConfig};
use std::collections::HashMap;
use std::sync::Arc;

#[tokio::test]
async fn event_trigger_registry_is_scoped_versioned_and_source_gated() {
    let journal_path = std::env::temp_dir().join(format!(
        "evohime-ipc-event-triggers-{}-{}.db",
        std::process::id(),
        uuid::Uuid::new_v4()
    ));
    let journal = EventJournal::open(&journal_path).expect("journal opens");
    let bridge = IpcBridge::new(journal.clone());
    let workspace_path = std::env::temp_dir().to_string_lossy().into_owned();
    let template = crate::workflow_templates::template("repository-research")
        .expect("repository research template");
    let mut definition = crate::event_trigger_runtime::TriggerDefinition {
        contract_version: crate::event_trigger_runtime::CONTRACT_VERSION.into(),
        trigger_id: "trigger-a".into(),
        owner_scope: "settings".into(),
        source_kind: crate::event_trigger_runtime::SourceKind::SystemEvent,
        event_kind: "task_completed".into(),
        workspace_path,
        workflow: crate::event_trigger_runtime::WorkflowBinding {
            workflow_id: "repository-research".into(),
            workflow_version: u64::from(template.version),
            execution_hash: crate::event_trigger_runtime::canonical_hash(template.graph())
                .expect("workflow hash"),
        },
        mapping: [("question".into(), "workspace".into())]
            .into_iter()
            .collect(),
        state: crate::event_trigger_runtime::TriggerState::Draft,
        content_hash: String::new(),
        created_at_ms: 1,
    };
    definition.content_hash =
        crate::event_trigger_runtime::canonical_hash(&definition).expect("definition hash");
    let response = bridge
        .dispatch_event_trigger_runtime(generated::EventTriggerRuntimeCommand {
            schema_version: 1,
            request_id: "save-1".into(),
            owner_scope: "settings".into(),
            operation: "save".into(),
            payload: serde_json::to_vec(&definition).expect("serialize definition"),
            expected_version: 0,
            idempotency_key: "save-1".into(),
        })
        .await;
    assert_eq!(response["status"], "ok");
    assert_eq!(response["version"], 1);

    let listed = bridge
        .dispatch_event_trigger_runtime(generated::EventTriggerRuntimeCommand {
            schema_version: 1,
            request_id: "list-1".into(),
            owner_scope: "settings".into(),
            operation: "list".into(),
            payload: Vec::new(),
            expected_version: 0,
            idempotency_key: "list-1".into(),
        })
        .await;
    assert_eq!(listed["triggers"][0]["version"], 1);
    assert_eq!(listed["sources"]["system_event"], "available");
    assert_eq!(listed["sources"]["local_workspace_event"], "available");

    let hidden = bridge
        .dispatch_event_trigger_runtime(generated::EventTriggerRuntimeCommand {
            schema_version: 1,
            request_id: "list-other".into(),
            owner_scope: "other".into(),
            operation: "list".into(),
            payload: Vec::new(),
            expected_version: 0,
            idempotency_key: "list-other".into(),
        })
        .await;
    assert!(hidden["triggers"].as_array().is_some_and(Vec::is_empty));

    let resumed = bridge
        .dispatch_event_trigger_runtime(generated::EventTriggerRuntimeCommand {
            schema_version: 1,
            request_id: "resume-1".into(),
            owner_scope: "settings".into(),
            operation: "resume".into(),
            payload: br#"{"trigger_id":"trigger-a"}"#.to_vec(),
            expected_version: 1,
            idempotency_key: "resume-1".into(),
        })
        .await;
    assert_eq!(resumed["status"], "ok");
    assert_eq!(resumed["trigger"]["state"], "active");

    let paused = bridge
        .dispatch_event_trigger_runtime(generated::EventTriggerRuntimeCommand {
            schema_version: 1,
            request_id: "pause-1".into(),
            owner_scope: "settings".into(),
            operation: "pause".into(),
            payload: br#"{"trigger_id":"trigger-a"}"#.to_vec(),
            expected_version: 2,
            idempotency_key: "pause-1".into(),
        })
        .await;
    assert_eq!(paused["status"], "ok");
    assert_eq!(paused["version"], 3);
    assert_eq!(paused["trigger"]["state"], "paused");

    let stale = bridge
        .dispatch_event_trigger_runtime(generated::EventTriggerRuntimeCommand {
            schema_version: 1,
            request_id: "stale-delete".into(),
            owner_scope: "settings".into(),
            operation: "delete".into(),
            payload: br#"{"trigger_id":"trigger-a"}"#.to_vec(),
            expected_version: 1,
            idempotency_key: "stale-delete".into(),
        })
        .await;
    assert_eq!(stale["error_code"], "stale_version");

    let deleted = bridge
        .dispatch_event_trigger_runtime(generated::EventTriggerRuntimeCommand {
            schema_version: 1,
            request_id: "delete-1".into(),
            owner_scope: "settings".into(),
            operation: "delete".into(),
            payload: br#"{"trigger_id":"trigger-a"}"#.to_vec(),
            expected_version: 3,
            idempotency_key: "delete-1".into(),
        })
        .await;
    assert_eq!(deleted["status"], "ok");
    assert_eq!(deleted["version"], 4);

    drop(bridge);
    drop(journal);
    let _ = std::fs::remove_file(journal_path);
}

#[tokio::test]
async fn active_system_trigger_starts_one_pinned_workflow_per_journal_event() {
    let journal_path = std::env::temp_dir().join(format!(
        "evohime-event-trigger-dispatch-{}-{}.db",
        std::process::id(),
        uuid::Uuid::new_v4()
    ));
    let journal = EventJournal::open(&journal_path).expect("journal opens");
    let bridge = IpcBridge::new(journal.clone());
    let template =
        crate::workflow_templates::template("repository-research").expect("workflow template");
    let mut definition = crate::event_trigger_runtime::TriggerDefinition {
        contract_version: crate::event_trigger_runtime::CONTRACT_VERSION.into(),
        trigger_id: "trigger-dispatch".into(),
        owner_scope: "settings".into(),
        source_kind: crate::event_trigger_runtime::SourceKind::SystemEvent,
        event_kind: "task_completed".into(),
        workspace_path: "C:/workspace".into(),
        workflow: crate::event_trigger_runtime::WorkflowBinding {
            workflow_id: template.template_id.clone(),
            workflow_version: u64::from(template.version),
            execution_hash: crate::event_trigger_runtime::canonical_hash(template.graph())
                .expect("workflow hash"),
        },
        mapping: [("question".into(), "workspace".into())]
            .into_iter()
            .collect(),
        state: crate::event_trigger_runtime::TriggerState::Active,
        content_hash: String::new(),
        created_at_ms: 1,
    };
    definition.content_hash =
        crate::event_trigger_runtime::canonical_hash(&definition).expect("definition hash");
    {
        let database = journal.database().lock().await;
        evohime_local_storage::put_event_trigger_definition(
            database.connection(),
            &definition.trigger_id,
            &definition.owner_scope,
            &definition,
            &definition.content_hash,
            1,
            1,
        )
        .expect("trigger persists");
    }
    let event = evohime_local_storage::EventRecord {
        sequence_id: 41,
        task_id: "ordinary-task".into(),
        event_type: "task.completed".into(),
        payload: br#"{"TaskCompleted":{"task_id":"ordinary-task","final_message":"must not be forwarded"}}"#.to_vec(),
        created_at: "2026-09-27T00:00:00Z".into(),
    };
    let mut runtime = crate::event_trigger_runtime::Runtime::default();
    bridge
        .dispatch_journalled_event_trigger(&event, &mut runtime)
        .await
        .expect("trigger dispatches");
    let run_id =
        super::ipc_bridge_event_trigger::trigger_run_id(&definition.trigger_id, event.sequence_id);
    let started = journal
        .workflow_run(&run_id)
        .await
        .expect("workflow lookup")
        .is_some();
    if !started {
        let database = journal.database().lock().await;
        let stored: Vec<u8> = database
            .connection()
            .query_row(
                "SELECT envelope_json FROM event_trigger_events WHERE event_id=?1",
                [&format!("event-{}", &run_id["event-trigger-".len()..])],
                |row| row.get(0),
            )
            .expect("outcome record exists");
        panic!(
            "workflow was not started; recorded result: {}",
            String::from_utf8_lossy(&stored)
        );
    }
    bridge
        .dispatch_journalled_event_trigger(&event, &mut runtime)
        .await
        .expect("duplicate journal event is ignored");
    let database = journal.database().lock().await;
    let events = evohime_local_storage::list_event_trigger_events(
        database.connection(),
        &definition.trigger_id,
        &definition.owner_scope,
        crate::task_memory::now_millis() as i64,
        10,
    )
    .expect("redacted history loads");
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].outcome, "dispatched");
    drop(database);
    drop(bridge);
    drop(journal);
    let _ = std::fs::remove_file(journal_path);
}

#[tokio::test]
async fn active_workspace_trigger_starts_pinned_workflow_for_matching_root() {
    let journal_path = std::env::temp_dir().join(format!(
        "evohime-workspace-trigger-dispatch-{}-{}.db",
        std::process::id(),
        uuid::Uuid::new_v4()
    ));
    let journal = EventJournal::open(&journal_path).expect("journal opens");
    let bridge = IpcBridge::new(journal.clone());
    let workspace = tempfile::tempdir().expect("workspace creates");
    let root = workspace.path().canonicalize().expect("workspace path");
    let file_path = root.join("changed.txt");
    std::fs::write(&file_path, "changed").expect("file exists");
    let template =
        crate::workflow_templates::template("repository-research").expect("workflow template");
    let mut definition = crate::event_trigger_runtime::TriggerDefinition {
        contract_version: crate::event_trigger_runtime::CONTRACT_VERSION.into(),
        trigger_id: "trigger-workspace".into(),
        owner_scope: "settings".into(),
        source_kind: crate::event_trigger_runtime::SourceKind::LocalWorkspaceEvent,
        event_kind: "file_changed".into(),
        workspace_path: root.to_string_lossy().into_owned(),
        workflow: crate::event_trigger_runtime::WorkflowBinding {
            workflow_id: template.template_id.clone(),
            workflow_version: u64::from(template.version),
            execution_hash: crate::event_trigger_runtime::canonical_hash(template.graph())
                .expect("workflow hash"),
        },
        mapping: [("question".into(), "path".into())].into_iter().collect(),
        state: crate::event_trigger_runtime::TriggerState::Active,
        content_hash: String::new(),
        created_at_ms: 1,
    };
    definition.content_hash =
        crate::event_trigger_runtime::canonical_hash(&definition).expect("definition hash");
    {
        let database = journal.database().lock().await;
        evohime_local_storage::put_event_trigger_definition(
            database.connection(),
            &definition.trigger_id,
            &definition.owner_scope,
            &definition,
            &definition.content_hash,
            1,
            1,
        )
        .expect("trigger persists");
    }
    let mut runtime = crate::event_trigger_runtime::Runtime::default();
    bridge
        .dispatch_workspace_event_trigger(&root, &file_path, "modified", &mut runtime)
        .await
        .expect("matching filesystem event dispatches");
    let runs = journal
        .list_workflow_runs(20)
        .await
        .expect("workflow runs load");
    assert_eq!(
        runs.iter()
            .filter(|run| run.task_id.starts_with("event-trigger-"))
            .count(),
        1
    );
    drop(bridge);
    drop(journal);
    let _ = std::fs::remove_file(journal_path);
}

#[tokio::test]
async fn hydrates_configured_catalog_and_uses_it_after_refresh_failure() {
    let journal_path = std::env::temp_dir().join(format!(
        "evohime-ipc-provider-catalog-recovery-{}-{}.db",
        std::process::id(),
        uuid::Uuid::new_v4()
    ));
    let journal = EventJournal::open(&journal_path).expect("journal opens");
    let route =
        ModelRouteConfig::openai_compatible("test-key", "https://provider.example/v1", "model-a");
    let profile = ProviderProfile::from_route_config(&route).expect("profile");
    let snapshot = ProviderCatalogSnapshot::fresh_from_catalog(
        &profile,
        &[evohime_model_gateway::ModelCatalogEntry {
            id: "model-a".into(),
            context_tokens: Some(8_192),
            max_output_tokens: Some(1_024),
        }],
        1,
        "a".repeat(64),
        1_000,
        2_000,
    )
    .expect("snapshot");
    let record = snapshot.to_storage_record(&profile).expect("record");
    {
        let database = journal.database().lock().await;
        assert!(evohime_local_storage::provider_profile_catalog_store::put(
            database.connection(),
            &record,
        )
        .expect("snapshot stores"));
    }

    let (coordinator, _events) = TaskCoordinator::new_with_journal(8, None, journal.clone());
    let route_name = "default".to_string();
    let bridge = IpcBridge::with_coordinator_and_approvals(
        journal.clone(),
        coordinator,
        ApprovalCoordinator::default(),
        Arc::new(ToolRegistry::bootstrap()),
        None,
        Some(ModelGatewayConfig {
            default_route: route_name.clone(),
            routes: HashMap::from([(route_name, route.clone())]),
        }),
    );

    let unobserved_projection = bridge
        .provider_catalog_projection(&route, Some("model-a"))
        .await;
    assert_eq!(unobserved_projection["catalog"]["state"], "unobserved");
    assert!(unobserved_projection["catalog"]["configured_model_eligible"].is_null());

    assert_eq!(bridge.hydrate_provider_catalog_snapshots().await, 1);
    let recovered = bridge
        .remember_provider_catalog_snapshot(
            &ModelRouteConfig::openai_compatible(
                "test-key",
                "https://provider.example/v1",
                "model-a",
            ),
            &[],
            Some(CatalogFailureCode::Network),
        )
        .await
        .expect("stale catalog returns recovered entries");
    assert_eq!(recovered[0].id, "model-a");

    let stored = {
        let database = journal.database().lock().await;
        evohime_local_storage::provider_profile_catalog_store::get(
            database.connection(),
            &profile.provider_id,
            &profile.credential_binding,
            &profile.region,
        )
        .expect("snapshot reads")
        .expect("snapshot exists")
    };
    let persisted = ProviderCatalogSnapshot::from_storage_record(&stored).expect("stale row");
    assert_eq!(persisted.revision, 2);
    assert_eq!(
        persisted.state,
        crate::free_provider_reliability_routing::ProviderCatalogState::Stale
    );
    assert_eq!(persisted.failure, Some(CatalogFailureCode::Network));

    let projection = bridge
        .provider_catalog_projection(&route, Some("model-a"))
        .await;
    assert_eq!(projection["catalog"]["state"], "stale");
    assert_eq!(projection["catalog"]["failure_code"], "network");
    assert_eq!(projection["catalog"]["configured_model_eligible"], false);
    assert_eq!(projection["provider"]["credential_status"], "configured");
    assert_eq!(projection["provider"]["id"], "custom_openai_compatible");
    assert_eq!(
        projection["provider"]["profile_id"],
        serde_json::Value::Null
    );
    assert_eq!(projection["models"][0]["id"], "model-a");
    let projection_text = serde_json::to_string(&projection).expect("projection serializes");
    assert!(!projection_text.contains("provider.example"));

    // A persisted credential rejection must not hydrate into the blocking
    // cache: the user may have fixed the key while Core was offline, and no
    // background refresh ever retries this state. The next dispatch must
    // re-check the credential live instead of failing closed for the TTL.
    let rejected = ProviderCatalogSnapshot::failure(
        &profile,
        3,
        "c".repeat(64),
        ProviderCatalogState::CredentialRejected,
        CatalogFailureCode::CredentialRejected,
        4_000,
        5_000,
    )
    .expect("credential-rejected snapshot");
    let rejected_record = rejected.to_storage_record(&profile).expect("record");
    {
        let database = journal.database().lock().await;
        assert!(evohime_local_storage::provider_profile_catalog_store::put(
            database.connection(),
            &rejected_record,
        )
        .expect("rejected snapshot stores"));
    }
    // Hydration skips the credential-rejected row fail-closed: it recovers
    // nothing (the previous stale snapshot stays cached) and the next
    // dispatch re-checks the credential live instead of blocking for the TTL.
    assert_eq!(bridge.hydrate_provider_catalog_snapshots().await, 0);
    let after_rejected = bridge
        .provider_catalog_projection(&route, Some("model-a"))
        .await;
    assert_eq!(after_rejected["catalog"]["state"], "stale");
    assert_eq!(
        after_rejected["provider"]["credential_status"],
        "configured"
    );
    assert!(!projection_text.contains("test-key"));

    let account_id = "0123456789abcdef0123456789abcdef";
    let cloudflare_route = ModelRouteConfig::openai_compatible(
        "cloudflare-token",
        evohime_model_gateway::ProviderProfileId::cloudflare_base_url(account_id)
            .expect("Cloudflare account URL"),
        "@cf/meta/llama-3.1-8b-instruct",
    )
    .with_provider_profile(
        evohime_model_gateway::ProviderProfileId::CloudflareWorkersAi,
        Some(account_id.into()),
    );
    let cloudflare_projection = bridge
        .provider_catalog_projection(&cloudflare_route, Some("@cf/meta/llama-3.1-8b-instruct"))
        .await;
    assert_eq!(
        cloudflare_projection["provider"]["id"],
        "cloudflare_workers_ai"
    );
    assert_eq!(
        cloudflare_projection["provider"]["profile_id"],
        "cloudflare_workers_ai"
    );
    let cloudflare_projection_text =
        serde_json::to_string(&cloudflare_projection).expect("projection serializes");
    assert!(!cloudflare_projection_text.contains(account_id));
    assert!(!cloudflare_projection_text.contains("cloudflare-token"));

    let now_ms = crate::task_memory::now_millis();
    let expired = ProviderCatalogSnapshot::fresh_from_catalog(
        &profile,
        &[evohime_model_gateway::ModelCatalogEntry {
            id: "model-a".into(),
            context_tokens: Some(8_192),
            max_output_tokens: Some(1_024),
        }],
        3,
        "b".repeat(64),
        now_ms.saturating_sub(2_000),
        now_ms.saturating_sub(1_000),
    )
    .expect("expired snapshot");
    bridge
        .provider_catalog_snapshots
        .write()
        .expect("catalog cache write lock")
        .insert(
            crate::free_provider_reliability_routing::provider_catalog_scope_key(&profile),
            expired,
        );
    let expired_projection = bridge
        .provider_catalog_projection(&route, Some("model-a"))
        .await;
    assert_eq!(expired_projection["catalog"]["state"], "expired");
    assert_eq!(
        expired_projection["catalog"]["configured_model_eligible"],
        false
    );

    let _ = std::fs::remove_file(journal_path);
}

#[tokio::test]
async fn rejected_model_selection_keeps_the_ipc_connection_open() {
    use prost::Message;
    use tokio::io::duplex;
    use wiremock::{
        matchers::{method, path},
        Mock, MockServer, ResponseTemplate,
    };

    // A provider catalogue that fails its size/entry guards used to turn
    // `core.selectModel` into a transport error. The shell then reconnected,
    // replayed the catalogue, auto-selected the first model and failed again,
    // forever. The command must answer with a typed rejection instead.
    let server = MockServer::start().await;
    let entries = (0..=evohime_model_gateway::MAX_MODEL_CATALOG_ENTRIES)
        .map(|index| serde_json::json!({ "id": format!("model-{index}") }))
        .collect::<Vec<_>>();
    Mock::given(method("GET"))
        .and(path("/v1/models"))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(serde_json::json!({ "data": entries })),
        )
        .mount(&server)
        .await;

    let journal_path = std::env::temp_dir().join(format!(
        "evohime-ipc-model-select-rejected-{}-{}.db",
        std::process::id(),
        uuid::Uuid::new_v4()
    ));
    let journal = EventJournal::open(&journal_path).expect("journal opens");
    let route =
        ModelRouteConfig::openai_compatible("test-key", format!("{}/v1", server.uri()), "model-0");
    let route_name = "default".to_string();
    let (coordinator, _events) = TaskCoordinator::new_with_journal(8, None, journal.clone());
    let bridge = IpcBridge::with_coordinator_and_approvals(
        journal.clone(),
        coordinator,
        ApprovalCoordinator::default(),
        Arc::new(ToolRegistry::bootstrap()),
        None,
        Some(ModelGatewayConfig {
            default_route: route_name.clone(),
            routes: HashMap::from([(route_name, route)]),
        }),
    );

    let (mut client, server) = duplex(64 * 1024);
    let (mut server_reader, mut server_writer) = tokio::io::split(server);
    let envelope = generated::CommandEnvelope {
        protocol: Some(protocol()),
        request_id: "select-model-1".into(),
        client_id: "shell".into(),
        core_instance_id: String::new(),
        session_epoch: 1,
        command: Some(generated::command_envelope::Command::SelectModel(
            generated::SelectModelRequest {
                model: "model-0".into(),
            },
        )),
    };
    transport::write_frame(&mut client, &envelope.encode_to_vec())
        .await
        .expect("request writes");
    bridge
        .process_once(&mut server_reader, &mut server_writer)
        .await
        .expect("selection rejection must not close the connection");
    let response = transport::read_frame(&mut client)
        .await
        .expect("response reads");
    let event = generated::EventEnvelope::decode(response.as_slice()).expect("event decodes");
    assert_eq!(event.event_type, "model.select.rejected");
    let payload: serde_json::Value =
        serde_json::from_slice(&event.payload).expect("payload decodes");
    assert_eq!(payload["reason"], "catalog_too_many_entries");

    drop(bridge);
    drop(journal);
    let _ = std::fs::remove_file(journal_path);
}

#[tokio::test]
async fn hive_model_catalog_does_not_replace_provider_errors_with_static_models() {
    use prost::Message;
    use tokio::io::duplex;
    use wiremock::{
        matchers::{method, path},
        Mock, MockServer, ResponseTemplate,
    };

    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/v1/models"))
        .respond_with(ResponseTemplate::new(503))
        .mount(&server)
        .await;

    let journal_path = std::env::temp_dir().join(format!(
        "evohime-ipc-hive-model-catalog-error-{}-{}.db",
        std::process::id(),
        uuid::Uuid::new_v4()
    ));
    let journal = EventJournal::open(&journal_path).expect("journal opens");
    let route =
        ModelRouteConfig::literouter("test-key", format!("{}/v1", server.uri()), "default:free");
    let (coordinator, _events) = TaskCoordinator::new_with_journal(8, None, journal.clone());
    let bridge = IpcBridge::with_coordinator_and_approvals(
        journal.clone(),
        coordinator,
        ApprovalCoordinator::default(),
        Arc::new(ToolRegistry::bootstrap()),
        None,
        Some(ModelGatewayConfig {
            default_route: "default".into(),
            routes: HashMap::from([("hive".into(), route)]),
        }),
    );

    let (mut client, server_stream) = duplex(64 * 1024);
    let (mut server_reader, mut server_writer) = tokio::io::split(server_stream);
    let envelope = generated::CommandEnvelope {
        protocol: Some(protocol()),
        request_id: "hive-model-catalog-1".into(),
        client_id: "shell".into(),
        core_instance_id: String::new(),
        session_epoch: 1,
        command: Some(generated::command_envelope::Command::ModelCatalog(
            generated::ModelCatalogRequest {
                mode: "hive_catalog".into(),
                model_id: "literouter:free".into(),
                confirm_possible_cost: false,
                provider: String::new(),
                profile_id: String::new(),
            },
        )),
    };
    transport::write_frame(&mut client, &envelope.encode_to_vec())
        .await
        .expect("request writes");
    bridge
        .process_once(&mut server_reader, &mut server_writer)
        .await
        .expect("catalog error must not close the IPC connection");
    let response = transport::read_frame(&mut client)
        .await
        .expect("response reads");
    let event = generated::EventEnvelope::decode(response.as_slice()).expect("event decodes");
    assert_eq!(event.event_type, "hive.model.catalog");
    let payload: serde_json::Value =
        serde_json::from_slice(&event.payload).expect("payload decodes");
    assert_eq!(payload["models"], serde_json::json!([]));
    assert_eq!(payload["error"], "provider_transport_error");

    drop(bridge);
    drop(journal);
    let _ = std::fs::remove_file(journal_path);
}

#[tokio::test]
async fn model_catalog_parallel_routes_do_not_pollute_cache() {
    use wiremock::{
        matchers::{method, path},
        Mock, MockServer, ResponseTemplate,
    };

    let server_a = MockServer::start().await;
    let server_b = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/v1/models"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "data": [{ "id": "route-a-model:free" }]
        })))
        .mount(&server_a)
        .await;
    Mock::given(method("GET"))
        .and(path("/v1/models"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "data": [{ "id": "route-b-model" }]
        })))
        .mount(&server_b)
        .await;

    let mut routes = std::collections::HashMap::new();
    let route_a = evohime_model_gateway::ModelRouteConfig {
        provider: evohime_model_gateway::providers::ProviderKind::LiteRouter,
        literouter: evohime_model_gateway::config::LiteRouterConfig {
            api_key: "key-a".into(),
            base_url: format!("{}/v1", server_a.uri()),
            model: "route-a-model:free".into(),
        },
        ..evohime_model_gateway::ModelRouteConfig::openai_compatible(
            "key-a",
            format!("{}/v1", server_a.uri()),
            "route-a-model:free",
        )
    };
    let mut route_b = evohime_model_gateway::ModelRouteConfig::openai_compatible(
        "key-b",
        format!("{}/v1", server_b.uri()),
        "route-b-model",
    );
    route_b.provider_profile_id = Some(evohime_model_gateway::ProviderProfileId::Custom);
    routes.insert("default".to_string(), route_a);
    routes.insert("custom-alt".to_string(), route_b);
    let gateway_config = evohime_model_gateway::ModelGatewayConfig {
        default_route: "default".to_string(),
        routes,
    };

    let directory = tempfile::tempdir().expect("temp dir");
    let journal_path = directory.path().join("catalog-parallel-routes.db");
    let journal = EventJournal::open(&journal_path).expect("journal opens");
    let (coordinator, _events) = TaskCoordinator::new_with_journal(8, None, journal.clone());
    let bridge = IpcBridge::with_coordinator_and_approvals(
        journal.clone(),
        coordinator,
        ApprovalCoordinator::default(),
        Arc::new(ToolRegistry::bootstrap()),
        None,
        Some(gateway_config),
    );

    let (res_a, res_b) = tokio::join!(
        bridge.fetch_model_catalog_payload("free", Some("literouter"), None),
        bridge.fetch_model_catalog_payload("paid", Some("openai_compatible"), Some("custom")),
    );

    assert_eq!(res_a["models"], serde_json::json!(["route-a-model:free"]));
    assert_eq!(res_b["models"], serde_json::json!(["route-b-model"]));
    let cache = bridge
        .provider_catalog_snapshots
        .read()
        .expect("cache read lock");
    assert_eq!(cache.len(), 2);

    drop(cache);
    drop(bridge);
    let _ = std::fs::remove_file(journal_path);
}
