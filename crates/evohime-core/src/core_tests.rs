pub(crate) use crate::*;

mod tests {
    use super::{
        observability, recovery, visible_agent_text, AgentRunError, CoreCommand, CoreEvent,
        CoreVersion, EventJournal, EventSink, ModelAgent, TaskCoordinator, TaskExecutor, ToolAgent,
        DEFAULT_TASK_TIMEOUT_SECONDS,
    };
    use evohime_model_gateway::{
        providers::{mock::MockProvider, ChatMessage, ChatRole},
        ChatResult, ModelGateway, NativeToolCall,
    };
    use evohime_permissions::{PermissionEngine, PermissionMode};
    use evohime_tool_runtime::ToolRegistry;
    use futures_util::future::BoxFuture;
    use std::sync::Arc;
    use tokio_util::sync::CancellationToken;

    #[tokio::test]
    async fn hive_codex_without_registered_project_does_not_run_api_route() {
        use evohime_hive_contract::settings::{HiveExecutionBackend, HiveSettings};
        let directory = tempfile::tempdir().unwrap();
        let journal = EventJournal::open(directory.path().join("events.db")).unwrap();
        let settings = HiveSettings {
            hive_execution_backend: HiveExecutionBackend::CodexCli,
            hive_codex_model: Some("test-codex-model".into()),
            hive_provider_profile: Some("api-profile".into()),
            hive_model: Some("api-model".into()),
            ..Default::default()
        };
        // Фикстура имитирует уже подтверждённое переключение без внешнего
        // Codex процесса или запроса модели.
        let scope = evohime_hive_contract::settings::HIVE_SETTINGS_SCOPE;
        let prior = journal
            .schema_configuration(scope)
            .await
            .unwrap()
            .map_or(0, |row| row.2);
        assert!(journal
            .save_schema_configuration(
                scope,
                &HiveSettings::schema_json(),
                &settings.to_json().unwrap(),
                prior + 1,
                1,
                prior
            )
            .await
            .unwrap());
        // И старый полный snapshot не должен сам переключить владельца.
        journal
            .save_hive_settings(&HiveSettings::default())
            .await
            .unwrap();
        let restored = journal.hive_settings().await.unwrap();
        assert_eq!(
            restored.hive_execution_backend,
            HiveExecutionBackend::CodexCli
        );
        assert_eq!(
            restored.hive_codex_model.as_deref(),
            Some("test-codex-model")
        );
        let agent = ToolAgent::new(
            Arc::new(ModelGateway::from_provider(Arc::new(MockProvider::new(
                "mock",
                vec!["unexpected API answer".into()],
            )))),
            Arc::new(ToolRegistry::bootstrap()),
        )
        .with_journal(journal);
        for route in ["hive", "hive_fallback"] {
            let (tx, mut rx) = tokio::sync::mpsc::channel(32);
            let result = agent
                .execute_in_conversation(
                    format!("task-{route}"),
                    "test".into(),
                    directory.path().to_path_buf(),
                    crate::ConversationExecutionContext {
                        preferred_route_hint: Some(route.into()),
                        ..Default::default()
                    },
                    CancellationToken::new(),
                    EventSink::new(tx),
                )
                .await;
            let expected = if route == "hive_fallback" {
                "hive_codex_fallback_forbidden"
            } else {
                "hive_codex_project_required"
            };
            assert!(matches!(result, Err(AgentRunError::Internal(ref code)) if code == expected));
            // Отказ должен произойти до запроса к API и выполнения инструментов.
            assert!(rx.try_recv().is_err());
        }
    }

    #[tokio::test]
    async fn paused_hive_queen_stops_before_another_model_request() {
        let directory = tempfile::tempdir().unwrap();
        let journal = EventJournal::open(directory.path().join("events.db")).unwrap();
        let mut settings = crate::hive_settings::HiveSettings::default();
        let path = directory.path().canonicalize().unwrap();
        let project_id = settings
            .register_project(&path.to_string_lossy(), Some("paused"), Default::default())
            .unwrap()
            .project_id
            .clone();
        journal.save_hive_settings(&settings).await.unwrap();
        journal
            .set_hive_project_paused(&project_id, true)
            .await
            .unwrap();
        let agent = ToolAgent::new(
            Arc::new(ModelGateway::from_provider(Arc::new(MockProvider::new(
                "mock",
                vec!["unexpected model answer".into()],
            )))),
            Arc::new(ToolRegistry::bootstrap()),
        )
        .with_journal(journal);
        let (tx, mut rx) = tokio::sync::mpsc::channel(128);
        let result = agent
            .execute_in_conversation(
                "pause-test".into(),
                "test".into(),
                path.clone(),
                crate::ConversationExecutionContext {
                    preferred_route_hint: Some("hive".into()),
                    hive_project_root: Some(path),
                    hive_project_id: Some(project_id),
                    ..Default::default()
                },
                CancellationToken::new(),
                EventSink::new(tx),
            )
            .await;
        assert!(matches!(result, Err(AgentRunError::Cancelled)));
        while let Ok(event) = rx.try_recv() {
            assert!(!matches!(
                event,
                CoreEvent::ModelTrace { .. } | CoreEvent::ToolStarted { .. }
            ));
        }
    }

    #[tokio::test]
    async fn codex_jsonl_agent_message_becomes_chat_event() {
        let line = r#"{"type":"item.completed","item":{"type":"agent_message","text":"Готово"}}"#;
        let (events, mut received) = tokio::sync::mpsc::channel(2);
        let events = EventSink::new(events);
        super::emit_codex_event(line, &events, "task-1").await;
        assert!(matches!(
            received.recv().await.unwrap(),
            CoreEvent::AssistantDelta { task_id, content }
                if task_id == "task-1" && content == "Готово"
        ));
    }

    #[tokio::test]
    async fn hive_agent_session_reuses_history_across_turns() {
        let directory = tempfile::tempdir().expect("temp dir");
        let journal =
            EventJournal::open(directory.path().join("hive-agent-session.db")).expect("journal");
        let session = "hive-agent-session";
        journal
            .accept_hive_agent_turn(session, "workspace-1", "turn-1", "first prompt")
            .await
            .expect("first turn is accepted");
        journal
            .append_hive_agent_result(session, "workspace-1", "turn-1", "first answer")
            .await
            .expect("first answer is stored");

        let first = journal
            .hive_agent_history(session)
            .await
            .expect("first history");
        assert_eq!(first.len(), 2);
        assert_eq!(first[0].role, ChatRole::User);
        assert_eq!(first[0].content, "first prompt");
        assert_eq!(first[1].role, ChatRole::Assistant);
        assert_eq!(first[1].content, "first answer");

        journal
            .accept_hive_agent_turn(session, "workspace-1", "turn-2", "second prompt")
            .await
            .expect("second turn is accepted");
        journal
            .append_hive_agent_result(session, "workspace-1", "turn-2", "second answer")
            .await
            .expect("second answer is stored");

        let second = journal
            .hive_agent_history(session)
            .await
            .expect("second history");
        assert_eq!(second.len(), 4);
        assert_eq!(second[2].content, "second prompt");
        assert_eq!(second[3].content, "second answer");
        assert!(journal
            .hive_agent_history("another-hive-agent-session")
            .await
            .expect("empty history")
            .is_empty());
    }

    #[tokio::test]
    async fn codex_cli_stream_keeps_output_bounded_before_process_exit() {
        let (events, mut received) = tokio::sync::mpsc::channel(1024);
        let events = EventSink::new(events);
        let drain_task = tokio::spawn(async move { while received.recv().await.is_some() {} });
        let (mut writer, reader) = tokio::io::duplex(64);
        let payload = vec![b'x'; super::CODEX_MAX_OUTPUT_BYTES + 1024];
        let writer_task = tokio::spawn(async move {
            tokio::io::AsyncWriteExt::write_all(&mut writer, &payload)
                .await
                .unwrap();
            tokio::io::AsyncWriteExt::shutdown(&mut writer)
                .await
                .unwrap();
        });
        let output = super::stream_codex_output(reader, events, "task-1".into(), false).await;
        writer_task.await.unwrap();
        assert_eq!(output.len(), super::CODEX_MAX_OUTPUT_BYTES + 1);
        drain_task.abort();
    }

    #[test]
    fn selected_model_overrides_empty_gateway_model_for_provenance() {
        assert_eq!(
            super::effective_model_name("", Some("  openai/gpt-4.1-mini  ")),
            "openai/gpt-4.1-mini"
        );
        assert_eq!(
            super::effective_model_name("gateway-default", None),
            "gateway-default"
        );
        assert_eq!(
            super::effective_model_name("gateway-default", Some("  ")),
            "gateway-default"
        );
    }

    /// Связь «кандидат ↔ эпизод» существует в данных, а не на бумаге:
    /// `provenance_source_id` берёт эпизод первым, и именно по этому
    /// значению `ambient_store` отклоняет кандидатов удалённого эпизода
    /// причиной `source_deleted`.
    #[test]
    fn episode_wins_the_provenance_source_id() {
        use crate::memory_extraction::RawEvidenceLocator;

        let ambient = RawEvidenceLocator {
            episode_id: "episode-7".to_owned(),
            ..RawEvidenceLocator::default()
        };
        assert_eq!(
            super::memory_provenance_source_id(&ambient).as_deref(),
            Some("episode-7")
        );
        // Даже если извлекатель заодно назвал сообщение, эпизод старше: без
        // этого удаление эпизода не нашло бы своих кандидатов.
        let mixed = RawEvidenceLocator {
            episode_id: "episode-7".to_owned(),
            message_id: "msg-1".to_owned(),
            ..RawEvidenceLocator::default()
        };
        assert_eq!(
            super::memory_provenance_source_id(&mixed).as_deref(),
            Some("episode-7")
        );
        // Диалоговый путь не изменился.
        let dialog = RawEvidenceLocator {
            message_id: "msg-1".to_owned(),
            ..RawEvidenceLocator::default()
        };
        assert_eq!(
            super::memory_provenance_source_id(&dialog).as_deref(),
            Some("msg-1")
        );
    }

    /// Неизвестное значение переменной не включает извлечение из речи.
    #[test]
    fn ambient_memory_mode_reads_the_environment_fail_safe() {
        use crate::memory_extraction::AmbientMemoryMode;

        assert_eq!(
            AmbientMemoryMode::parse(std::env::var("EVOHIME_AMBIENT_MEMORY").ok().as_deref()),
            super::ambient_memory_mode()
        );
        assert_eq!(
            AmbientMemoryMode::parse(Some("pending")),
            AmbientMemoryMode::Pending
        );
        assert_eq!(AmbientMemoryMode::parse(Some("on")), AmbientMemoryMode::Off);
    }

    /// The chat shows what the model said before it called a tool, so the
    /// printed call itself must not travel with it.
    #[test]
    fn strips_printed_tool_calls_from_the_visible_reply() {
        let content = concat!(
            "Прочитаю документ.\n",
            "<function_calls>\n",
            "<invoke name=\"read\">\n",
            "<parameter name=\"path\">README.md</parameter>\n",
            "</invoke>\n",
            "</function_calls>\n",
            "Жду результата..."
        );

        assert_eq!(visible_agent_text(content), "Прочитаю документ.");
    }

    #[test]
    fn keeps_a_reply_that_carries_no_tool_call() {
        assert_eq!(visible_agent_text("  Готово.  "), "Готово.");
        assert_eq!(visible_agent_text("<function_calls>\n<invoke/>"), "");
    }

    /// Whole tasks have no wall-clock deadline by default (`0` disables the
    /// task-level timeout), while individual model calls remain bounded.
    #[test]
    fn task_has_no_default_wall_clock_timeout() {
        let per_request = crate::provider_resilience::ProviderResilienceConfig::default();
        assert_eq!(DEFAULT_TASK_TIMEOUT_SECONDS, 0);
        assert!(per_request.model_timeout_secs > 0);
    }

    struct NeverExecutor;

    #[tokio::test]
    async fn approval_coordinator_resolves_pending_request_once() {
        let coordinator = super::ApprovalCoordinator::default();
        let approval_id = uuid::Uuid::new_v4();
        let receiver = coordinator.register(approval_id).await;

        assert!(coordinator.resolve(approval_id, true).await);
        assert!(!coordinator.resolve(approval_id, false).await);
        assert!(receiver.await.expect("approval response"));
    }

    #[tokio::test]
    async fn routing_approval_waits_for_explicit_decision_and_times_out() {
        let registry = super::RoutingApprovalRegistry::default();
        let (event_tx, mut receiver) = tokio::sync::mpsc::channel(4);
        let events = EventSink::new(event_tx);
        let cancellation = CancellationToken::new();
        let waiting = {
            let registry = registry.clone();
            let cancellation = cancellation.clone();
            let events = events.clone();
            tokio::spawn(async move {
                registry
                    .wait_for_decision(super::RoutingApprovalWait {
                        task_id: "task",
                        run_id: "run",
                        trace_id: "trace",
                        route_id: "cloud",
                        timeout_ms: 1_000,
                        events: &events,
                        cancellation: &cancellation,
                    })
                    .await
            })
        };
        assert!(
            matches!(receiver.recv().await, Some(CoreEvent::PendingRoutingApproval { route_id, .. }) if route_id == "cloud")
        );
        assert!(registry.resolve("trace", true).await.is_ok());
        assert!(waiting.await.unwrap().unwrap());

        let timeout_result = registry
            .wait_for_decision(super::RoutingApprovalWait {
                task_id: "task",
                run_id: "run",
                trace_id: "trace-timeout",
                route_id: "cloud",
                timeout_ms: 1,
                events: &events,
                cancellation: &cancellation,
            })
            .await
            .unwrap();
        assert!(!timeout_result);
        assert!(registry.resolve("trace-timeout", true).await.is_err());
    }

    #[test]
    fn agent_identity_includes_short_name() {
        assert!(super::AGENT_IDENTITY_PROMPT.contains("Ева"));
        assert!(super::AGENT_IDENTITY_PROMPT.contains("EvoHime"));
    }

    #[test]
    fn capability_archive_hash_mismatch_is_rejected_before_install() {
        let error = super::verify_capability_archive_hash(b"trusted archive", &"0".repeat(64))
            .expect_err("tampered archive must be rejected");
        assert!(error.contains("SHA-256 mismatch"));
    }

    #[test]
    fn agent_system_prompt_explains_workspace_research_flow() {
        let prompt = super::build_agent_system_prompt(
            &["glob".into(), "list_dir".into(), "read".into()],
            false,
        );
        assert!(!prompt.contains("C:\\Projects\\demo"));
        assert!(!prompt.contains("C:\\Users\\"));
        assert!(prompt.contains("list_dir"));
        assert!(prompt.contains("glob"));
        assert!(prompt.contains("не сформулировал конкретное поручение"));
        assert!(prompt.contains("Не проси путь или структуру повторно"));
        assert!(prompt.contains("не увеличивай бюджет без прогресса"));
    }

    #[test]
    fn agent_system_prompt_only_names_tools_available_in_the_session() {
        let prompt = super::build_agent_system_prompt(&["read".into(), "write".into()], false);
        assert!(prompt.contains("Используй только инструменты из списка ниже"));
        assert!(prompt.contains("read — {\"path\":\"README.md\"}"));
        assert!(!prompt.contains("glob"));
        assert!(!prompt.contains("grep"));
        assert!(prompt.contains("Git-инструментов в этой сессии нет"));

        let research = super::build_agent_system_prompt(
            &[
                "list_dir".into(),
                "glob".into(),
                "read".into(),
                "grep".into(),
                "goal_create".into(),
                "goal_verify".into(),
            ],
            false,
        );
        assert!(research.contains("начни с адресного поиска"));
        assert!(research.contains("не обходи каталоги последовательно"));
        assert!(!research.contains("сначала вызови list_dir"));
        assert!(research.contains("glob — {\"pattern\":\"**/*.rs\"}"));
        assert!(research.contains("grep — {\"query\":\"pattern\",\"path\":\".\"}"));
        assert!(research.contains("objective и success_criteria должны покрыть исходный результат"));
        assert!(research.contains("передай Core-confirmed evidence_ref из вывода инструмента"));
        assert!(
            research.contains("После подтверждения цели ответь по исходной просьбе и в её формате")
        );
        assert!(
            research.contains("само наличие файла или собственное утверждение модели недостаточно")
        );
        assert!(research.contains("обязательно передай regex: true"));
        assert!(research.contains("Ответ count: 0 означает лишь отсутствие совпадений"));

        let workflow = super::build_agent_system_prompt(
            &[
                "workflow_get_catalog".into(),
                "workflow_start".into(),
                "workflow_get_status".into(),
                "workflow_cancel".into(),
            ],
            false,
        );
        assert!(workflow.contains("сначала вызови workflow_get_catalog"));
        assert!(workflow.contains("available=true"));

        let profile_a = super::build_agent_system_prompt_profile(&["read".into()], false);
        let profile_b = super::build_agent_system_prompt_profile(&["read".into()], false);
        assert_eq!(profile_a.profile_id, super::SYSTEM_PROMPT_PROFILE_ID);
        assert_eq!(profile_a.profile_hash, profile_b.profile_hash);
        let reordered = super::build_agent_system_prompt_profile(
            &["git_status".into(), "read".into(), "git_status".into()],
            false,
        );
        let ordered =
            super::build_agent_system_prompt_profile(&["read".into(), "git_status".into()], false);
        assert_eq!(ordered, reordered);
        assert!(ordered.text.starts_with(super::AGENT_IDENTITY_PROMPT));
        assert!(ordered.text.contains("Режим текущей сессии:"));
        assert!(ordered.text.contains("Разрешения и ограничения:"));
        assert!(ordered
            .text
            .contains("Контракты инструментов и рабочие правила:"));
        let chat = super::build_agent_system_prompt_profile(&[], false);
        assert!(chat.text.starts_with(super::AGENT_IDENTITY_PROMPT));
        assert!(chat
            .text
            .contains("универсальный персональный AI-ассистент"));
        assert!(!chat.text.contains("Корень workspace уже выбран"));
        assert!(!chat
            .text
            .contains("не вызывай инструмент с пустым объектом"));
        let edit = super::build_agent_system_prompt_profile(&["edit".into(), "read".into()], false);
        assert!(edit
            .text
            .contains("либо patch (unified diff), либо old_text и new_text"));
        assert!(!edit.text.contains("edit принимает только JSON"));
        assert!(profile_a.profile_hash.starts_with("sha256:"));
        assert!(
            !profile_a.text.contains("вызывай только один инструмент"),
            "system prompt must not contradict fan-out execution"
        );
        let with_skill_load =
            super::build_agent_system_prompt_profile(&["read".into(), "skill_load".into()], false);
        assert!(with_skill_load
            .section_ids
            .contains(&"skill_progressive_disclosure"));
        assert_ne!(profile_a.profile_hash, with_skill_load.profile_hash);
    }

    #[test]
    fn run_agent_budget_guidance_appears_only_when_the_tool_is_available() {
        let with_agent =
            super::build_agent_system_prompt_profile(&["read".into(), "run_agent".into()], false);
        assert!(with_agent
            .section_ids
            .contains(&"run_agent_budget_contract"));
        assert!(with_agent.text.contains("max_steps"));
        assert!(with_agent.text.contains("жёсткого потолка нет"));

        let without_agent = super::build_agent_system_prompt_profile(&["read".into()], false);
        assert!(!without_agent
            .section_ids
            .contains(&"run_agent_budget_contract"));
    }

    #[test]
    fn shell_tool_gets_usage_guidance_without_replacing_readonly_tools() {
        let with_shell = super::build_agent_system_prompt_profile(
            &[
                "read".into(),
                "bash".into(),
                "shell".into(),
                "list_dir".into(),
            ],
            false,
        );
        assert!(with_shell.section_ids.contains(&"shell_tool_usage"));
        assert!(with_shell
            .section_ids
            .contains(&"prefer_readonly_fs_over_shell"));
        assert!(with_shell
            .text
            .contains("Для изучения проекта не используй shell"));
        assert!(with_shell
            .text
            .contains("Одиночную программу без конвейера запускай через bash"));
        assert!(
            with_shell.text.contains(if cfg!(windows) {
                "командную строку PowerShell"
            } else {
                "командную строку sh (POSIX)"
            }),
            "the guidance must name the shell this system starts"
        );

        // The platform shell is named next to bash wherever bash is kept apart
        // from the typed git tools, so it cannot become a way around them.
        assert!(with_shell
            .text
            .contains("не выполняй git-команды через bash или shell."));
        let with_git =
            super::build_agent_system_prompt_profile(&["git_status".into(), "shell".into()], false);
        assert!(with_git
            .text
            .contains("Не заменяй эти вызовы bash или shell"));

        let without_shell =
            super::build_agent_system_prompt_profile(&["read".into(), "bash".into()], false);
        assert!(!without_shell.section_ids.contains(&"shell_tool_usage"));
        assert!(!without_shell
            .section_ids
            .contains(&"prefer_readonly_fs_over_shell"));
        assert!(without_shell
            .text
            .contains("не выполняй git-команды через bash."));
    }

    #[test]
    fn system_prompt_contract_examples_match_tool_schemas() {
        for (tool, input) in [
            ("git_status", serde_json::json!({})),
            (
                "edit",
                serde_json::json!({"path":"x","expected_hash":"hash","old_text":"a","new_text":"b"}),
            ),
            (
                "edit",
                serde_json::json!({"path":"x","expected_hash":"hash","patch":"--- a/x"}),
            ),
            (
                "grep",
                serde_json::json!({"query":"a|b","path":".","regex":true}),
            ),
        ] {
            let schema = evohime_tool_runtime::builtin_input_schema(tool);
            let validator = jsonschema::validator_for(&schema).expect("tool schema compiles");
            assert!(validator.validate(&input).is_ok(), "{tool}: {input}");
        }
    }

    #[test]
    fn shell_catalog_probe_satisfies_the_declared_schema() {
        let probe = super::catalog_preflight_input("shell");
        assert_eq!(probe, serde_json::json!({ "command": "Get-Location" }));
        let schema = evohime_tool_runtime::builtin_input_schema("shell");
        let compiled = jsonschema::validator_for(&schema).expect("shell schema compiles");
        assert!(
            compiled.validate(&probe).is_ok(),
            "catalog probe must satisfy the declared shell schema"
        );
    }

    #[test]
    fn catalog_preflight_uses_safe_workspace_arguments_for_filesystem_tools() {
        assert_eq!(
            super::catalog_preflight_input("glob"),
            serde_json::json!({ "path": ".", "pattern": "**/*" })
        );
        assert_eq!(
            super::catalog_preflight_input("list_dir"),
            serde_json::json!({ "path": "." })
        );
        assert_eq!(
            super::catalog_preflight_input("read"),
            serde_json::json!({ "path": "." })
        );
        assert_eq!(
            super::catalog_preflight_input("grep"),
            serde_json::json!({ "query": "EvoHime", "path": "." })
        );
        // The declared kernel tool must stay in the authorized snapshot: its
        // probe input has to satisfy the same schema the model sees.
        let analysis_probe = super::catalog_preflight_input("run_analysis");
        assert_eq!(
            analysis_probe,
            serde_json::json!({ "operation": "json_parse", "args": "{}" })
        );
        let schema = evohime_tool_runtime::builtin_input_schema("run_analysis");
        let compiled = jsonschema::validator_for(&schema).expect("run_analysis schema compiles");
        assert!(
            compiled.validate(&analysis_probe).is_ok(),
            "catalog probe must satisfy the declared run_analysis schema"
        );
        // edit must stay in the authorized snapshot too: an
        // existing-file edit is impossible without it, and a probe rejected by
        // the runtime removes the tool from the model catalog silently.
        let patch_probe = super::catalog_preflight_input("edit");
        let patch_schema = evohime_tool_runtime::builtin_input_schema("edit");
        let patch_compiled =
            jsonschema::validator_for(&patch_schema).expect("edit schema compiles");
        assert!(
            patch_compiled.validate(&patch_probe).is_ok(),
            "catalog probe must satisfy the declared edit schema"
        );
        assert!(super::requires_workspace_research_catalog(
            "Изучи проект и расскажи, как он устроен"
        ));
        assert!(super::model_is_waiting_instead_of_reporting(
            "Жду результата от glob"
        ));
        assert!(!super::model_is_waiting_instead_of_reporting(
            "Проект состоит из Android-приложения и Gradle-модуля."
        ));
    }

    #[test]
    fn git_tool_contract_exposes_safe_repository_workflow() {
        let prompt = super::build_agent_system_prompt(
            &[
                "git_status".into(),
                "git_diff".into(),
                "git_commit".into(),
                "git_pull".into(),
                "git_push".into(),
            ],
            false,
        );
        assert!(prompt.contains("git_pull"));
        assert!(prompt.contains("git_push"));
        assert!(prompt.contains("действуй по правилам проекта и настройкам разрешений"));

        let hive_prompt = super::build_agent_system_prompt(&["git_push".into()], true);
        assert!(hive_prompt.contains("настройку публикации проекта в Улье"));
        assert!(hive_prompt.contains("имеет приоритет над конфликтующими правилами репозитория"));

        let pull = evohime_tool_runtime::builtin_input_schema("git_pull");
        assert_eq!(pull["properties"]["remote"]["type"], "string");
        assert_eq!(pull["additionalProperties"], false);
        let push = evohime_tool_runtime::builtin_input_schema("git_push");
        assert_eq!(push["properties"]["force"]["type"], "boolean");
        assert_eq!(push["additionalProperties"], false);
    }

    #[test]
    fn parses_legacy_git_mutation_calls() {
        let content = r#"
<function_calls>
[{"tool_name":"git_pull","arguments":{"remote":"origin","branch":"main"}},
 {"tool_name":"git_push","arguments":{"remote":"origin","branch":"main","force":false}}]
</function_calls>
        "#;
        let calls = super::parse_legacy_function_calls(content, 5);
        assert_eq!(
            calls
                .iter()
                .map(|call| call.name.as_str())
                .collect::<Vec<_>>(),
            ["git_pull", "git_push"]
        );
        assert!(calls[0].arguments.contains("origin"));
        assert!(calls[1].arguments.contains("force"));
    }

    #[test]
    fn parses_plain_git_calls_without_read_only_arguments() {
        let status = super::parse_plain_tool_call(
            "Выполняю последовательно.\n\ngit.status\n\nЖду результата.",
            8,
        )
        .expect("plain git status call");
        assert_eq!(status.name, "git_status");
        assert_eq!(status.arguments, "{}");

        let pull =
            super::parse_plain_tool_call("Выполняю обновление.\n\ngit.pull\n\nЖду результата.", 9)
                .expect("plain git pull call");
        assert_eq!(pull.name, "git_pull");
        assert_eq!(pull.arguments, "{}");
    }

    #[test]
    fn legacy_tool_allowlist_covers_the_runtime_registry() {
        let registry = ToolRegistry::bootstrap();
        let names = registry
            .list()
            .into_iter()
            .map(|tool| tool.name)
            .collect::<Vec<_>>();
        assert!(super::LEGACY_TOOL_NAMES
            .iter()
            .all(|name| names.contains(name)));
    }

    #[test]
    fn parses_plain_no_argument_browser_tool_calls() {
        let call = super::parse_plain_tool_call(
            "Открываю текущую вкладку.\n\nbrowser.session.read\n\nЖду результата.",
            10,
        )
        .expect("plain browser read call");
        assert_eq!(call.name, "browser_session_read");
        assert_eq!(call.arguments, "{}");

        let xml =
            super::parse_xml_named_tool_call("<browser_session_close></browser_session_close>", 11)
                .expect("xml browser close call");
        assert_eq!(xml.name, "browser_session_close");
        assert_eq!(xml.arguments, "{}");
    }

    #[test]
    fn parses_legacy_text_function_calls() {
        let content = r#"
<function_calls>
<invoke name="list_dir">
<parameter name="path">.</parameter>
</invoke>
<invoke name="bash">
<parameter name="command">dir /B</parameter>
</invoke>
        </function_calls>
"#;
        let calls = super::parse_legacy_function_calls(content, 2);
        assert_eq!(calls.len(), 2);
        assert_eq!(calls[0].name, "list_dir");
        assert_eq!(calls[0].arguments, r#"{"path":"."}"#);
        assert_eq!(calls[1].name, "bash");
        assert_eq!(calls[1].arguments, r#"{"command":"dir /B"}"#);
    }

    #[test]
    fn parses_json_function_call_blocks_for_mutating_tools() {
        let content = r#"
<function_calls>
[{"tool_name":"edit","arguments":{"path":"tests/a.rs","patch":"--- a/tests/a.rs\n+++ b/tests/a.rs\n@@"}}]
</function_calls>
"#;
        let calls = super::parse_legacy_function_calls(content, 4);
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].name, "edit");
        assert!(calls[0].arguments.contains("tests/a.rs"));
    }

    #[test]
    fn survey_prompt_only_describes_available_actions() {
        let queen = super::build_agent_system_prompt_profile(&["hive_delegate_agent".into()], true);
        assert!(queen.text.contains("`role` и `prompt`"));
        assert!(queen.text.contains("непересекающихся областей"));
        assert!(queen.text.contains("Core ограничит область записи"));
        assert!(queen.text.contains("ровно один подтверждённый путь"));
        assert!(queen.text.contains("не убирай scope для обхода"));
        assert!(!queen.text.contains("hive_register_role"));
        assert!(!queen.section_ids.contains(&"goal_lifecycle_contract"));
        let worker =
            super::build_agent_system_prompt_profile(&["edit".into(), "grep".into()], true);
        assert!(worker.text.contains("old_text и new_text"));
        assert!(worker.text.contains("grep с query"));
    }

    #[test]
    fn parses_explicit_natural_filesystem_intent() {
        let call = super::parse_natural_tool_intent(
            "Продолжу изучение. Вызываю list_dir для папки `crates`.",
            3,
        )
        .expect("filesystem intent");
        assert_eq!(call.name, "list_dir");
        assert_eq!(call.arguments, r#"{"path":"crates"}"#);
        assert!(super::parse_natural_tool_intent("Инструмент list_dir доступен.", 3).is_none());

        // A textual `glob` call still carries only a directory, so the legacy
        // parser routes it to the listing operation instead of failing a
        // mask-required glob call.
        let call = super::parse_natural_tool_intent(
            "Продолжу изучение. Вызываю glob для папки `crates`.",
            3,
        )
        .expect("legacy listing intent");
        assert_eq!(call.name, "list_dir");
        assert_eq!(call.arguments, r#"{"path":"crates"}"#);
    }

    #[test]
    fn parses_nested_json_arguments_from_natural_tool_intent() {
        let call = super::parse_natural_tool_intent(
            r#"Продолжу изучение.
```json
{"tool":"read","arguments":{"path":"Cargo.toml"}}
```"#,
            4,
        )
        .expect("filesystem intent");
        assert_eq!(call.name, "read");
        assert_eq!(call.arguments, r#"{"path":"Cargo.toml"}"#);
    }

    impl TaskExecutor for NeverExecutor {
        fn execute(
            &self,
            _task_id: String,
            _prompt: String,
            cancellation: CancellationToken,
            _events: EventSink,
        ) -> BoxFuture<'static, Result<String, AgentRunError>> {
            Box::pin(async move {
                cancellation.cancelled().await;
                Err(AgentRunError::Cancelled)
            })
        }
    }

    #[test]
    fn core_exposes_version() {
        assert!(!CoreVersion::current().is_empty());
    }

    struct ToolCallingExecutor;

    impl TaskExecutor for ToolCallingExecutor {
        fn execute(
            &self,
            task_id: String,
            _prompt: String,
            _cancellation: CancellationToken,
            events: EventSink,
        ) -> BoxFuture<'static, Result<String, AgentRunError>> {
            Box::pin(async move {
                let _ = events
                    .send(CoreEvent::ToolStarted {
                        task_id: task_id.clone(),
                        tool_name: "list_dir".into(),
                        arguments: r#"{"path":"."}"#.into(),
                    })
                    .await;
                Ok("done".into())
            })
        }
    }

    #[tokio::test]
    async fn tool_started_event_appends_a_real_audit_record() {
        let (coordinator, mut events) =
            TaskCoordinator::new_with_executor(8, Some(Arc::new(ToolCallingExecutor)));
        coordinator
            .dispatch(CoreCommand::StartTask {
                task_id: "task-audit-tool".into(),
                prompt: "list files".into(),
                workspace_root: None,
                hive_project_root: None,
                hive_project_id: None,
                preferred_route_hint: None,
                conversation: None,
                goal_id: None,
                session_binding: None,
            })
            .await
            .expect("start dispatches");
        assert!(matches!(
            events.recv().await,
            Ok(CoreEvent::TaskStarted { .. })
        ));
        assert!(matches!(
            events.recv().await,
            Ok(CoreEvent::ToolStarted { .. })
        ));

        let mut records = Vec::new();
        for _ in 0..50 {
            records = coordinator.audit_records().await;
            if records
                .iter()
                .any(|record| record.kind == super::audit::AuditKind::ToolCall)
            {
                break;
            }
            tokio::task::yield_now().await;
        }

        let tool_call = records
            .iter()
            .find(|record| record.kind == super::audit::AuditKind::ToolCall)
            .expect("tool call audit record is appended");
        assert_eq!(tool_call.actor, "task-audit-tool");
        assert_eq!(tool_call.event_id, "tool.started");
        assert_eq!(
            tool_call.fields.get("tool_name").map(String::as_str),
            Some("list_dir")
        );

        let jsonl = coordinator.audit_jsonl().await;
        assert!(jsonl.contains("\"kind\":\"tool_call\""));
        assert!(jsonl.contains("list_dir"));
    }

    #[tokio::test]
    async fn task_failed_event_appends_a_failure_audit_record() {
        struct FailingExecutor;
        impl TaskExecutor for FailingExecutor {
            fn execute(
                &self,
                _task_id: String,
                _prompt: String,
                _cancellation: CancellationToken,
                _events: EventSink,
            ) -> BoxFuture<'static, Result<String, AgentRunError>> {
                Box::pin(async move { Err(AgentRunError::Timeout(1)) })
            }
        }

        let (coordinator, mut events) =
            TaskCoordinator::new_with_executor(8, Some(Arc::new(FailingExecutor)));
        coordinator
            .dispatch(CoreCommand::StartTask {
                task_id: "task-audit-failure".into(),
                prompt: "fail please".into(),
                workspace_root: None,
                hive_project_root: None,
                hive_project_id: None,
                preferred_route_hint: None,
                conversation: None,
                goal_id: None,
                session_binding: None,
            })
            .await
            .expect("start dispatches");
        assert!(matches!(
            events.recv().await,
            Ok(CoreEvent::TaskStarted { .. })
        ));
        assert!(matches!(
            events.recv().await,
            Ok(CoreEvent::RoutingTrace { .. })
        ));
        assert!(matches!(
            events.recv().await,
            Ok(CoreEvent::AssistantDelta { .. })
        ));
        assert!(matches!(
            events.recv().await,
            Ok(CoreEvent::TaskFailed { .. })
        ));

        let mut records = Vec::new();
        for _ in 0..50 {
            records = coordinator.audit_records().await;
            if records
                .iter()
                .any(|record| record.kind == super::audit::AuditKind::Failure)
            {
                break;
            }
            tokio::task::yield_now().await;
        }

        let failure = records
            .iter()
            .find(|record| record.kind == super::audit::AuditKind::Failure)
            .expect("failure audit record is appended");
        assert_eq!(failure.actor, "task-audit-failure");
        assert_eq!(failure.event_id, "task.failed");
        assert_eq!(
            failure.fields.get("error_code").map(String::as_str),
            Some("timeout")
        );
        assert_eq!(
            failure.fields.get("source").map(String::as_str),
            Some("core")
        );
        assert_eq!(
            failure.fields.get("operation").map(String::as_str),
            Some("task.execute")
        );
        assert!(!failure.fields.contains_key("error"));
    }

    #[tokio::test]
    async fn starts_and_stops_a_task_without_blocking_the_core() {
        let (coordinator, mut events) = TaskCoordinator::new(8);
        coordinator
            .dispatch(CoreCommand::StartTask {
                task_id: "task-1".into(),
                prompt: "hello".into(),
                workspace_root: None,
                hive_project_root: None,
                hive_project_id: None,
                preferred_route_hint: None,
                conversation: None,
                goal_id: None,
                session_binding: None,
            })
            .await
            .expect("start dispatches");
        assert_eq!(
            events.recv().await.expect("started event"),
            CoreEvent::TaskStarted {
                task_id: "task-1".into(),
                prompt: evohime_model_provenance::OMITTED_MESSAGE_MARKER.into()
            }
        );
        coordinator
            .dispatch(CoreCommand::StopTask {
                task_id: "task-1".into(),
            })
            .await
            .expect("stop dispatches");
        assert!(matches!(
            events.recv().await.expect("routing trace event"),
            CoreEvent::RoutingTrace { .. }
        ));
        assert_eq!(
            events.recv().await.expect("stopped event"),
            CoreEvent::TaskStopped {
                task_id: "task-1".into()
            }
        );
    }

    #[test]
    fn strips_legacy_function_blocks_from_user_facing_message() {
        let message = super::strip_legacy_function_blocks(
            "Готово.\n<function_calls><invoke name=\"read\" /></function_calls>",
        );
        assert_eq!(message, "Готово.");
    }

    #[test]
    fn detects_delivery_requirements_from_change_request() {
        let requirements = super::DeliveryRequirements::from_prompt(
            "исправь код, проверь cargo test и создай commit",
        );
        assert!(requirements.mutation);
        assert!(requirements.verification);
        assert!(requirements.commit);
        assert!(!requirements.diff_check);
        assert_eq!(
            requirements.missing(false, false, true, false),
            vec!["внести изменение", "создать commit"]
        );
    }

    #[test]
    fn detects_project_creation_as_a_required_mutation() {
        let requirements =
            super::DeliveryRequirements::from_prompt("Создай проект и напиши main.py");

        assert!(requirements.mutation);
        assert_eq!(
            requirements.missing(false, false, true, false),
            vec!["внести изменение"]
        );
    }

    #[test]
    fn negated_change_and_verification_instructions_do_not_require_them() {
        let requirements = super::DeliveryRequirements::from_prompt(
            "Выполни команду python3 hello.py. Не изменяй файлы и не проверяй результат.",
        );

        assert!(!requirements.mutation);
        assert!(!requirements.verification);
    }

    #[test]
    fn negated_change_does_not_hide_a_later_positive_mutation() {
        let requirements = super::DeliveryRequirements::from_prompt(
            "Не изменяй существующие файлы, но создай новый hello.py.",
        );

        assert!(requirements.mutation);
    }

    #[test]
    fn detects_diff_check_as_a_commit_prerequisite() {
        let requirements = super::DeliveryRequirements::from_prompt(
            "добавь тест, выполни cargo test, git diff --check и создай commit",
        );
        assert!(requirements.verification);
        assert!(requirements.diff_check);
        assert!(requirements.commit);
        assert!(requirements.verification_command);
    }

    #[test]
    fn git_diff_check_alone_does_not_require_heavy_verification_command() {
        let requirements = super::DeliveryRequirements::from_prompt(
            "исправь docs/README.md и проверь через git diff --check",
        );
        assert!(requirements.mutation);
        assert!(requirements.verification);
        assert!(requirements.diff_check);
        assert!(!requirements.verification_command);
        let required_tools = super::delivery_required_tool_ids(super::DeliveryRequirements {
            research: true,
            ..requirements
        });
        assert!(required_tools.contains(&"glob"));
        assert!(required_tools.contains(&"grep"));
        assert!(required_tools.contains(&"read"));
    }

    #[test]
    fn delivery_gate_uses_resolved_command_and_exit_code() {
        let success = super::recovery::ToolOutcome::success(evohime_tool_runtime::ToolResult {
            output: String::new(),
            structured: serde_json::json!({ "exit_code": 0, "timed_out": false }),
        });
        let failed = super::recovery::ToolOutcome::success(evohime_tool_runtime::ToolResult {
            output: String::new(),
            structured: serde_json::json!({ "exit_code": 1, "timed_out": false }),
        });
        assert_eq!(
            super::classify_shell_verification(r#"{"program":"echo","args":["check"]}"#, &success,),
            (None, None)
        );
        assert_eq!(
            super::classify_shell_verification(
                r#"{"program":"cargo","args":["test","-p","evohime-core"]}"#,
                &success,
            ),
            (Some(true), None)
        );
        assert_eq!(
            super::classify_shell_verification(
                r#"{"program":"git","args":["diff","--check"]}"#,
                &failed,
            ),
            (None, Some(false))
        );
        assert_eq!(
            super::classify_shell_verification(
                r#"{"program":".\\gradlew.bat","args":["testDebugUnitTest"]}"#,
                &success,
            ),
            (Some(true), None)
        );
        assert_eq!(
            super::classify_shell_verification(
                r#"{"program":"npm","args":["run","build"]}"#,
                &success,
            ),
            (Some(true), None)
        );
        assert_eq!(
            super::classify_shell_verification(
                r#"{"program":"npm","args":["run","lint"]}"#,
                &success,
            ),
            (None, None)
        );
        assert_eq!(
            super::classify_shell_verification(
                r#"{"program":"dotnet","args":["run","--project","tests/RadioBatteryParser.Tests/RadioBatteryParser.Tests.csproj"]}"#,
                &success,
            ),
            (Some(true), None)
        );
        assert_eq!(
            super::classify_shell_verification(
                r#"{"program":"dotnet","args":["run","--project=src/TrayCharge.csproj"]}"#,
                &success,
            ),
            (None, None)
        );
        assert_eq!(
            super::classify_shell_verification(
                r#"{"program":"dotnet","args":["run","--project=src/TrayCharge.Tests.csproj"]}"#,
                &failed,
            ),
            (Some(false), None)
        );
        assert_eq!(
            super::classify_shell_verification(
                r#"{"program":"python3","args":["-m","pytest","-q"]}"#,
                &failed,
            ),
            (Some(false), None)
        );
        assert_eq!(
            super::classify_tool_verification(
                "run_script",
                r#"{"interpreter":"powershell","script":"scripts/documentation.tests.ps1"}"#,
                &success,
            ),
            (Some(true), None)
        );
        assert_eq!(
            super::classify_tool_verification(
                "run_script",
                r#"{"interpreter":"python","script":"scripts/generate.py"}"#,
                &success,
            ),
            (None, None)
        );
        assert_eq!(
            super::classify_tool_verification(
                "cargo_test",
                r#"{"package":"evohime-core"}"#,
                &success,
            ),
            (Some(true), None)
        );
    }

    #[test]
    fn typed_git_diff_check_verifies_patch_without_claiming_tests() {
        let requirements = super::DeliveryRequirements::from_prompt(
            "Убери подпись, проверь diff, создай локальный commit.",
        );
        assert!(requirements.verification);
        assert!(!requirements.verification_command);
        assert!(super::delivery_required_tool_ids(requirements).contains(&"git_diff"));

        for (structured, expected) in [
            (serde_json::json!({"status_code": 0}), None),
            (
                serde_json::json!({"status_code": 0, "diff_check": {"schema_version": 1, "passed": true}}),
                Some(true),
            ),
            (
                serde_json::json!({"status_code": 0, "diff_check": {"schema_version": 1, "passed": false}}),
                Some(false),
            ),
            (
                serde_json::json!({"status_code": 1, "diff_check": {"schema_version": 1, "passed": true}}),
                Some(false),
            ),
        ] {
            let outcome = super::recovery::ToolOutcome::success(evohime_tool_runtime::ToolResult {
                output: String::new(),
                structured,
            });
            assert_eq!(
                super::classify_tool_verification("git_diff", "{}", &outcome),
                (None, expected)
            );
        }
    }

    #[test]
    fn workspace_rag_query_uses_hive_task_body_and_stays_bounded() {
        let prompt = [
            "[Hive Role: implementer]",
            "Выполни строго свою часть задачи.",
            "",
            "Проверь парсер батареи и добавь тесты.",
        ]
        .join("\n");
        assert_eq!(
            super::bounded_workspace_rag_query(&prompt, Some("implementer")),
            "Проверь парсер батареи и добавь тесты."
        );

        let long_body = "исследуй модуль ".repeat(80);
        let long_prompt = format!("[Hive Role: researcher]\nИнструкция роли.\n\n{long_body}");
        let query = super::bounded_workspace_rag_query(&long_prompt, Some("researcher"));
        assert!(query.chars().count() <= 512);
        assert!(query
            .chars()
            .last()
            .is_some_and(|character| !character.is_whitespace()));
        assert!(query.starts_with("исследуй модуль"));
    }

    #[test]
    fn workspace_rag_query_preserves_short_non_hive_prompt() {
        assert_eq!(
            super::bounded_workspace_rag_query("Найди функцию чтения батареи", None),
            "Найди функцию чтения батареи"
        );

        let long_prompt = "найди функцию ".repeat(80);
        let query = super::bounded_workspace_rag_query(&long_prompt, None);
        assert!(query.chars().count() <= 512);
        assert!(query.starts_with("найди функцию"));
        assert!(query
            .chars()
            .last()
            .is_some_and(|character| !character.is_whitespace()));
    }

    #[test]
    fn workspace_rag_error_trace_codes_are_bounded() {
        use crate::workspace_rag::RagError;

        assert_eq!(
            super::workspace_rag_error_reason_code(&RagError::InvalidConfig(
                "query must contain 1..512 characters".into()
            )),
            "query_too_long"
        );
        assert_eq!(
            super::workspace_rag_error_reason_code(&RagError::InvalidConfig(
                "planner.query".into()
            )),
            "invalid_query_plan"
        );
    }

    #[test]
    fn detects_research_requirement_and_keeps_it_open_until_observed() {
        let requirements = super::DeliveryRequirements::from_prompt("изучи проект");
        assert!(requirements.research);
        assert_eq!(
            requirements.missing(false, false, false, false),
            vec!["изучить workspace и подготовить отчёт"]
        );
        assert!(!super::DeliveryRequirements::from_prompt("привет").research);
    }

    #[test]
    fn delivery_gate_finishes_research_before_mutation() {
        let requirements = super::DeliveryRequirements {
            research: true,
            mutation: true,
            verification: true,
            diff_check: true,
            commit: true,
            verification_command: false,
        };
        let first_research_step = super::delivery_next_step(
            requirements,
            super::DeliveryProgress {
                research_done: false,
                mutation_done: false,
                verification_done: false,
                commit_done: false,
                research_observations: 0,
                research_has_overview: false,
                research_has_content: false,
                research_has_search: false,
            },
        );
        assert!(first_research_step.contains("адресного поиска"));
        assert!(!first_research_step.contains("list_dir с полным"));
        let mutation_step = super::delivery_next_step(
            requirements,
            super::DeliveryProgress {
                research_done: true,
                mutation_done: false,
                verification_done: false,
                commit_done: false,
                research_observations: 5,
                research_has_overview: true,
                research_has_content: true,
                research_has_search: true,
            },
        );
        assert!(mutation_step.contains("edit"));
        assert!(!mutation_step.contains("Не вызывай read"));
        let mut progress = super::DeliveryProgress {
            research_done: false,
            mutation_done: false,
            verification_done: false,
            commit_done: false,
            research_observations: 1,
            research_has_overview: true,
            research_has_content: false,
            research_has_search: false,
        };
        // A successful search covers both content and search in a single call.
        let search = super::delivery_next_step(requirements, progress);
        assert!(search.contains("grep") && search.contains("query"));
        assert!(!search.contains("TODO"));
        // With no search tool, request a known file instead.
        progress.research_has_search = true;
        let read = super::delivery_next_step(requirements, progress);
        assert!(read.contains("read") && read.contains("путь"));
        assert!(!read.contains("Cargo.toml"));

        let locator_step = super::delivery_next_step(
            requirements,
            super::DeliveryProgress {
                research_observations: 8,
                research_has_content: true,
                research_has_search: false,
                research_has_overview: false,
                ..progress
            },
        );
        assert!(locator_step.contains("glob"));
        assert!(locator_step.contains("не пиши отчёт"));

        let queen_step = super::delivery_next_step_for_agent(
            requirements,
            super::DeliveryProgress {
                research_done: true,
                mutation_done: false,
                verification_done: false,
                commit_done: false,
                research_observations: 3,
                research_has_overview: true,
                research_has_content: true,
                research_has_search: true,
            },
            true,
        );
        assert!(queen_step.contains("hive_delegate_agent"));
        assert!(queen_step.contains("implementer"));
        assert!(!queen_step.contains("edit"));
    }

    #[test]
    fn reported_composer_request_counts_as_a_required_mutation() {
        // Regression: this prompt requested an edit but the intent router saw
        // more inspection keywords than the edit marker, so the delivery gate
        // demanded write from a read-only loadout.
        let requirements = super::DeliveryRequirements::from_prompt(
            "Изучи исходный код EvoHime. Найди композер и конфигурацию моделей. \
             Проверь, есть ли в API параметр thinking, покажи отчёт и добавь \
             в композер элемент выбора режима thinking.",
        );

        assert!(requirements.research);
        assert!(requirements.mutation);
        assert!(requirements.verification);
    }

    #[test]
    fn a_read_only_intent_drops_an_unsupported_mutation_requirement() {
        let mut requirements = super::DeliveryRequirements {
            mutation: true,
            ..Default::default()
        };
        let reconciliation = super::reconcile_delivery_requirements(&mut requirements, false);
        assert!(reconciliation.mutation_skipped);
        assert!(!requirements.mutation);
        assert!(!reconciliation.verification_promoted);

        let mut supported = super::DeliveryRequirements {
            mutation: true,
            ..Default::default()
        };
        let reconciliation = super::reconcile_delivery_requirements(&mut supported, true);
        assert!(!reconciliation.mutation_skipped);
        assert!(supported.mutation);
    }

    #[test]
    fn a_required_commit_promotes_verification() {
        let mut requirements = super::DeliveryRequirements {
            commit: true,
            ..Default::default()
        };
        let reconciliation = super::reconcile_delivery_requirements(&mut requirements, false);
        assert!(reconciliation.verification_promoted);
        assert!(requirements.verification);
    }

    #[test]
    fn inspection_without_a_change_or_test_command_keeps_verification_off() {
        let cases = [
            ("проверь репозиторий", false, false),
            ("проверь, проходят ли тесты", true, false),
            ("изучи проект", false, false),
            ("проверь и исправь код", true, true),
        ];
        for (prompt, expected_verification, router_mutation) in cases {
            let mut requirements = super::DeliveryRequirements::from_prompt(prompt);
            super::reconcile_delivery_requirements(&mut requirements, router_mutation);
            assert_eq!(requirements.verification, expected_verification, "{prompt}");
        }
    }

    #[test]
    fn audit_topics_do_not_require_executing_tests_or_builds() {
        for prompt in [
            "Проведи аудит пятью исследователями: архитектура, производительность, надёжность, тесты и интерфейс. Не изменяй файлы. Объедини результаты в отчёт.",
            "Проверь архитектуру, тесты и сборку; изучи cargo test и npm test как часть CI.",
            "Audit the project: architecture, reliability, tests and build pipeline; report findings only.",
            "Review test coverage and cargo test configuration.",
            "Изучи тесты. Не запускай тесты.",
            "Review tests. Do not run cargo test.",
        ] {
            let mut requirements = super::DeliveryRequirements::from_prompt(prompt);
            super::reconcile_delivery_requirements(&mut requirements, false);
            assert!(!requirements.verification_command, "{prompt}");
            assert!(!requirements.verification, "{prompt}");
            assert!(
                requirements.missing(true, false, false, false).is_empty(),
                "{prompt}"
            );
        }
    }

    #[test]
    fn explicit_verification_commands_remain_required_without_mutation() {
        for prompt in [
            "Изучи архитектуру и запусти тесты.",
            "Проверь, проходят ли тесты.",
            "Ничего не изменяй. Выполни cargo test.",
            "Do not change anything. Run the tests.",
            "Run `dotnet test`.",
            "cargo test --workspace",
            "`cargo test`.",
            "Выполни npm run lint.",
            "Проведи тестирование.",
            "pytest",
            "Собери проект.",
        ] {
            let mut requirements = super::DeliveryRequirements::from_prompt(prompt);
            super::reconcile_delivery_requirements(&mut requirements, false);
            assert!(requirements.verification_command, "{prompt}");
            assert!(requirements.verification, "{prompt}");
            assert_eq!(
                requirements.missing(true, false, false, false),
                vec!["проверить результат"],
                "{prompt}"
            );
            assert!(
                requirements.missing(true, false, true, false).is_empty(),
                "{prompt}"
            );
        }
    }

    #[test]
    fn read_only_survey_prompt_does_not_require_mutation_or_commit() {
        let requirements = super::DeliveryRequirements::from_prompt(
            "ПЕРЕД ТЕМ КАК ПЛАНИРОВАТЬ ИЗМЕНЕНИЯ: проверь checkout, перед коммитом перечитай правила. \
             Изучи и исследуй проект без внесения изменений.",
        );
        assert!(requirements.research);
        assert!(!requirements.mutation);
        assert!(!requirements.verification);
        assert!(!requirements.commit);
    }

    #[test]
    fn checking_existing_commits_never_requires_creating_one() {
        let prompt = "Прочитай AGENTS.md проекта EvoHime. Проверь последние три коммита main и результаты CI для последнего коммита. Кратко сообщи фактическое состояние проекта со ссылками на источники. Ничего не изменяй.";
        let mut requirements = super::DeliveryRequirements::from_prompt(prompt);
        super::reconcile_delivery_requirements(&mut requirements, true);
        assert!(!requirements.mutation);
        assert!(!requirements.verification);
        assert!(!requirements.commit);
        assert!(requirements.missing(true, false, false, false).is_empty());

        for prompt in [
            "Проверь последние три коммита и CI для последнего коммита.",
            "Исправь баг из предыдущего коммита.",
            "Read the last three commits and report the CI status.",
            "Объясни, что делает git commit.",
            "Не создавай коммит.",
            "Не нужно делать коммит.",
        ] {
            assert!(
                !super::DeliveryRequirements::from_prompt(prompt).commit,
                "{prompt}"
            );
        }
        for prompt in [
            "Создай локальный коммит.",
            "Исправь баг и закоммить.",
            "Проверь дерево и сделай git commit.",
            "Commit the changes.",
            "Create a commit and push.",
            "Коммит и пуш",
        ] {
            assert!(
                super::DeliveryRequirements::from_prompt(prompt).commit,
                "{prompt}"
            );
        }
    }

    #[test]
    fn unavailable_requirements_are_dropped_instead_of_failing_the_task() {
        let mut requirements = super::DeliveryRequirements {
            mutation: true,
            verification: true,
            ..Default::default()
        };
        let dropped = requirements.degrade_unavailable(&["read".to_string(), "grep".to_string()]);
        assert!(dropped.contains(&"mutation"));
        assert!(dropped.contains(&"verification"));
        assert!(!requirements.mutation);
        assert!(!requirements.verification);

        let mut supported = super::DeliveryRequirements {
            mutation: true,
            ..Default::default()
        };
        assert!(supported
            .degrade_unavailable(&["write".to_string()])
            .is_empty());
        assert!(supported.mutation);
    }

    #[test]
    fn verification_without_a_command_runner_is_dropped() {
        let mut requirements = super::DeliveryRequirements {
            verification: true,
            diff_check: true,
            verification_command: true,
            ..Default::default()
        };
        assert_eq!(
            requirements.degrade_unavailable(&["read".to_string()]),
            vec!["verification"]
        );
        assert!(!requirements.verification);
        assert!(!requirements.diff_check);

        let mut supported = super::DeliveryRequirements {
            verification: true,
            diff_check: false,
            ..Default::default()
        };
        assert!(supported
            .degrade_unavailable(&["bash".to_string()])
            .is_empty());
        assert!(supported.verification);
    }

    #[test]
    fn commit_requires_both_commit_and_verification_tools() {
        let mut requirements = super::DeliveryRequirements {
            commit: true,
            ..Default::default()
        };
        assert_eq!(
            requirements.degrade_unavailable(&["git_commit".to_string()]),
            vec!["commit"]
        );
        assert!(!requirements.commit);

        let mut supported = super::DeliveryRequirements {
            commit: true,
            ..Default::default()
        };
        assert!(supported
            .degrade_unavailable(&["git_commit".to_string(), "bash".to_string()])
            .is_empty());
        assert!(supported.commit);
    }

    #[test]
    fn parses_tagged_tool_call_format() {
        let call =
            super::parse_tagged_tool_call(r#"<tool_call>read(path="README.md")</tool_call>"#, 4)
                .expect("tagged tool call");
        assert_eq!(call.name, "read");
        assert_eq!(call.arguments, r#"{"path":"README.md"}"#);
        let xml_call = super::parse_tagged_tool_call(
            "<tool_name>read</tool_name><tool_input>{\"path\": \"README.md\"}</tool_input>",
            5,
        )
        .expect("structured tool call");
        assert_eq!(xml_call.name, "read");
        assert_eq!(xml_call.arguments, r#"{"path":"README.md"}"#);
        let code_call =
            super::parse_tagged_tool_call(r#"<tool_code>read(path="README.md")</tool_code>"#, 6)
                .expect("tool code call");
        assert_eq!(code_call.name, "read");
        let plain_call =
            super::parse_plain_tool_call("read\npath: README.md", 7).expect("plain tool call");
        assert_eq!(plain_call.name, "read");
        assert_eq!(plain_call.arguments, r#"{"path":"README.md"}"#);
        let xml_named = super::parse_xml_named_tool_call(
            "<read><parameter>path>README.md</parameter></read>",
            8,
        )
        .expect("xml named tool call");
        assert_eq!(xml_named.name, "read");
        assert_eq!(xml_named.arguments, r#"{"path":"README.md"}"#);
    }

    #[tokio::test]
    async fn stop_cancels_an_active_executor() {
        let (coordinator, mut events) =
            TaskCoordinator::new_with_executor(8, Some(Arc::new(NeverExecutor)));
        coordinator
            .dispatch(CoreCommand::StartTask {
                task_id: "task-cancel".into(),
                prompt: "wait".into(),
                workspace_root: None,
                hive_project_root: None,
                hive_project_id: None,
                preferred_route_hint: None,
                conversation: None,
                goal_id: None,
                session_binding: None,
            })
            .await
            .expect("start dispatches");
        assert!(matches!(
            events.recv().await,
            Ok(CoreEvent::TaskStarted { .. })
        ));
        coordinator
            .dispatch(CoreCommand::StopTask {
                task_id: "task-cancel".into(),
            })
            .await
            .expect("stop dispatches");
        assert!(matches!(
            events.recv().await.expect("routing trace event"),
            CoreEvent::RoutingTrace { .. }
        ));
        assert_eq!(
            events.recv().await.expect("stopped event"),
            CoreEvent::TaskStopped {
                task_id: "task-cancel".into()
            }
        );
    }

    #[tokio::test]
    async fn streams_a_model_response_as_core_events() {
        let gateway = ModelGateway::from_provider(Arc::new(MockProvider::new(
            "mock",
            vec!["hello ".into(), "from core".into()],
        )));
        let agent = ModelAgent::new(Arc::new(gateway));
        let (event_tx, mut receiver) = tokio::sync::mpsc::channel(8);
        let events = EventSink::new(event_tx);
        let result = agent
            .run_once("task-2", "say hello", &events)
            .await
            .expect("mock model succeeds");
        assert_eq!(result, "hello from core");
        assert_eq!(
            receiver.recv().await.expect("first delta"),
            CoreEvent::AssistantDelta {
                task_id: "task-2".into(),
                content: "hello ".into()
            }
        );
        assert_eq!(
            receiver.recv().await.expect("second delta"),
            CoreEvent::AssistantDelta {
                task_id: "task-2".into(),
                content: "from core".into()
            }
        );
        assert_eq!(
            receiver.recv().await.expect("completed event"),
            CoreEvent::TaskCompleted {
                task_id: "task-2".into(),
                final_message: "hello from core".into(),
                terminal_status: None,
            }
        );
    }

    // ToolAgent's bounded orchestration future has a large state machine. Give
    // this integration-shaped unit test an explicit stack so the test harness
    // cannot abort before the runtime's own bounded loop is exercised.
    #[test]
    fn executes_a_safe_filesystem_tool_and_returns_to_the_model() {
        std::thread::Builder::new()
            .name("evohime-tool-agent-test".into())
            .stack_size(16 * 1024 * 1024)
            .spawn(|| {
                tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                    .expect("test runtime builds")
                    .block_on(executes_a_safe_filesystem_tool_and_returns_to_the_model_inner());
            })
            .expect("test thread starts")
            .join()
            .expect("test thread completes");
    }

    async fn executes_a_safe_filesystem_tool_and_returns_to_the_model_inner() {
        let workspace =
            std::env::temp_dir().join(format!("evohime-core-tool-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&workspace);
        std::fs::write(workspace.join("needle.txt"), "needle in a file").expect("fixture writes");
        let provider = MockProvider::with_tool_call_sequence(
            "mock",
            vec![
                ChatResult {
                    content: String::new(),
                    thinking: None,
                    tool_calls: vec![NativeToolCall {
                        id: "call-1".into(),
                        name: "grep".into(),
                        arguments: r#"{"query":"needle"}"#.into(),
                    }],
                    usage: None,
                },
                ChatResult {
                    content: "found it".into(),
                    ..ChatResult::default()
                },
            ],
        );
        let agent = ToolAgent::new(
            Arc::new(ModelGateway::from_provider(Arc::new(provider))),
            Arc::new(ToolRegistry::bootstrap()),
        );
        let (event_tx, mut receiver) = tokio::sync::mpsc::channel(16);
        let events = EventSink::new(event_tx);
        let result = agent
            .run_once("task-tools", "find needle", &workspace, &events)
            .await
            .expect("tool loop succeeds");
        assert_eq!(result, "found it");
        // Контекст собирается перед каждым model call (план 01), поэтому
        // `ModelContext` приходит на каждой итерации и не является разделителем
        // между остальными событиями.
        let mut observed = Vec::new();
        while let Ok(event) = receiver.try_recv() {
            observed.push(event);
        }
        assert!(observed.iter().any(|event| matches!(
            event,
            CoreEvent::ModelContext { workspace_path, context: Some(projection), .. }
                if workspace_path == &workspace.display().to_string()
                    && projection.context_ledger_hash.len() == 64
        )));
        let tool_started = observed
            .iter()
            .position(|event| matches!(event, CoreEvent::ToolStarted { .. }))
            .expect("tool start is observed");
        let tool_output = observed
            .iter()
            .position(|event| matches!(event, CoreEvent::ToolOutput { output, .. } if output.contains("needle")))
            .expect("tool output is observed");
        let completed = observed
            .iter()
            .position(|event| matches!(event, CoreEvent::TaskCompleted { final_message, .. } if final_message == "found it"))
            .expect("task completion is observed");
        assert!(tool_started < tool_output && tool_output < completed);
        let _ = std::fs::remove_dir_all(workspace);
    }

    #[test]
    fn identical_read_loop_is_capped_and_forces_a_final_answer() {
        std::thread::Builder::new()
            .name("evohime-duplicate-loop-test".into())
            .stack_size(32 * 1024 * 1024)
            .spawn(|| {
                tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                    .expect("test runtime builds")
                    .block_on(identical_read_loop_is_capped_and_forces_a_final_answer_inner());
            })
            .expect("test thread starts")
            .join()
            .expect("test thread completes");
    }

    async fn identical_read_loop_is_capped_and_forces_a_final_answer_inner() {
        let workspace =
            std::env::temp_dir().join(format!("evohime-duplicate-loop-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&workspace);
        std::fs::write(workspace.join("a.txt"), "alpha\nbeta\ngamma").expect("fixture writes");
        // Размазанный цикл: чередование одинакового чтения и разных поисков.
        // Скользящее окно допускает такие повторы бесконечно; пожизненный
        // бюджет обязан остановить их и довести задачу до ответа.
        let mut sequence = Vec::new();
        sequence.push(ChatResult {
            content: "обзор проекта".into(),
            thinking: None,
            tool_calls: vec![NativeToolCall {
                id: "list-0".into(),
                name: "list_dir".into(),
                arguments: r#"{"path":"."}"#.into(),
            }],
            usage: None,
        });
        for step in 0..15 {
            sequence.push(ChatResult {
                content: "промежуточный шаг".into(),
                thinking: None,
                tool_calls: vec![NativeToolCall {
                    id: format!("read-{step}"),
                    name: "read".into(),
                    arguments: r#"{"path":"a.txt","limit":80}"#.into(),
                }],
                usage: None,
            });
            sequence.push(ChatResult {
                content: "промежуточный шаг".into(),
                thinking: None,
                tool_calls: vec![NativeToolCall {
                    id: format!("search-{step}"),
                    name: "grep".into(),
                    arguments: format!(r#"{{"query":"needle-{step}"}}"#),
                }],
                usage: None,
            });
        }
        sequence.push(ChatResult {
            content: "готово".into(),
            ..ChatResult::default()
        });
        let provider = MockProvider::with_tool_call_sequence("mock", sequence);
        let agent = ToolAgent::new(
            Arc::new(ModelGateway::from_provider(Arc::new(provider))),
            Arc::new(ToolRegistry::bootstrap()),
        );
        let (event_tx, mut receiver) = tokio::sync::mpsc::channel(512);
        let events = EventSink::new(event_tx);
        let result = agent
            .run_once(
                "task-duplicate-loop",
                "прочитай a.txt и скажи, что внутри",
                &workspace,
                &events,
            )
            .await
            .expect("loop task completes with a final answer");
        let mut read_executions = 0_usize;
        while let Ok(event) = receiver.try_recv() {
            if let CoreEvent::ToolStarted { tool_name, .. } = event {
                if tool_name == "read" {
                    read_executions += 1;
                }
            }
        }
        assert!(
            read_executions <= 5,
            "identical read must be capped by the lifetime budget, got {read_executions}"
        );
        // Эскалация обязана завершить задачу до исчерпания скрипта: финальный
        // ответ приходит как промежуточный текст модели после принудительного
        // tool-free шага, а не как последний элемент последовательности.
        assert!(result.starts_with("промежуточный шаг"));
        assert!(result.contains("Результат может быть неполным"));
        let _ = std::fs::remove_dir_all(workspace);
    }

    #[test]
    fn full_reread_of_covered_range_is_typed_no_progress() {
        std::thread::Builder::new()
            .name("evohime-read-coverage-test".into())
            .stack_size(32 * 1024 * 1024)
            .spawn(|| {
                tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                    .expect("test runtime builds")
                    .block_on(full_reread_of_covered_range_is_typed_no_progress_inner());
            })
            .expect("test thread starts")
            .join()
            .expect("test thread completes");
    }

    async fn full_reread_of_covered_range_is_typed_no_progress_inner() {
        let workspace =
            std::env::temp_dir().join(format!("evohime-read-coverage-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&workspace);
        std::fs::write(workspace.join("a.txt"), "alpha\nbeta\ngamma").expect("fixture writes");
        let provider = MockProvider::with_tool_call_sequence(
            "mock",
            vec![
                ChatResult {
                    content: String::new(),
                    thinking: None,
                    tool_calls: vec![NativeToolCall {
                        id: "read-1".into(),
                        name: "read".into(),
                        arguments: r#"{"path":"a.txt"}"#.into(),
                    }],
                    usage: None,
                },
                ChatResult {
                    content: String::new(),
                    thinking: None,
                    tool_calls: vec![NativeToolCall {
                        id: "read-2".into(),
                        name: "read".into(),
                        arguments: r#"{"path":"a.txt"}"#.into(),
                    }],
                    usage: None,
                },
                ChatResult {
                    content: "итог".into(),
                    ..ChatResult::default()
                },
            ],
        );
        let agent = ToolAgent::new(
            Arc::new(ModelGateway::from_provider(Arc::new(provider))),
            Arc::new(ToolRegistry::bootstrap()),
        );
        let (event_tx, mut receiver) = tokio::sync::mpsc::channel(256);
        let events = EventSink::new(event_tx);
        let result = agent
            .run_once(
                "task-read-coverage",
                "прочитай a.txt и скажи, что внутри",
                &workspace,
                &events,
            )
            .await
            .expect("coverage task completes with a final answer");
        assert_eq!(result, "итог");
        let mut content_outputs = 0_usize;
        let mut previous_result_pointer = false;
        while let Ok(event) = receiver.try_recv() {
            match event {
                CoreEvent::ToolOutput { output, .. }
                    if output.contains("предыдущий результат получен на шаг") =>
                {
                    previous_result_pointer = true;
                }
                CoreEvent::ToolOutput { output, .. } if output.contains("alpha") => {
                    content_outputs += 1;
                }
                _ => {}
            }
        }
        // Only the first read returns file content; the identical re-read is
        // answered by Core before touching the file system with a short pointer
        // to the previous result instead of the file body.
        assert_eq!(
            content_outputs, 1,
            "a fully covered re-read must not execute, got {content_outputs}"
        );
        assert!(
            previous_result_pointer,
            "the rejected re-read must point at the previous result"
        );
        let _ = std::fs::remove_dir_all(workspace);
    }

    #[test]
    fn reference_read_does_not_seed_primary_read_coverage() {
        std::thread::Builder::new()
            .name("evohime-reference-read-isolation".into())
            .stack_size(32 * 1024 * 1024)
            .spawn(|| {
                tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                    .expect("test runtime")
                    .block_on(reference_read_does_not_seed_primary_read_coverage_inner());
            })
            .expect("test thread")
            .join()
            .expect("test completes");
    }

    async fn reference_read_does_not_seed_primary_read_coverage_inner() {
        use crate::workspace_sets as sets;
        let temp = tempfile::tempdir().expect("tempdir");
        let primary = temp.path().join("primary");
        let reference = temp.path().join("reference");
        std::fs::create_dir(&primary).unwrap();
        std::fs::create_dir(&reference).unwrap();
        std::fs::write(primary.join("notes.txt"), "primary-marker").unwrap();
        std::fs::write(reference.join("notes.txt"), "reference-marker").unwrap();
        let set = sets::configure_project_set(
            "project-fixture",
            0,
            sets::ProjectFolderConfig {
                name: "Fixture".into(),
                primary_path: primary
                    .canonicalize()
                    .unwrap()
                    .to_string_lossy()
                    .into_owned(),
                references: vec![sets::ProjectReferenceFolder {
                    root_id: "ref-data".into(),
                    path: reference
                        .canonicalize()
                        .unwrap()
                        .to_string_lossy()
                        .into_owned(),
                }],
                expected_hash: None,
            },
            None,
            1,
        )
        .unwrap();
        let task = uuid::Uuid::new_v4().to_string();
        let chat = "chat-reference-test";
        let pinned = sets::pin_chat_workspace(
            &set,
            sets::TaskWorkspaceSelection {
                set_id: set.id.clone(),
                version: set.version,
                content_hash: set.content_hash.clone(),
                reference_root_ids: vec!["ref-data".into()],
            },
            &sets::TrustedChatTask {
                task_id: &task,
                conversation_id: chat,
                workspace_root: &primary,
            },
        )
        .unwrap();
        let journal = EventJournal::open(temp.path().join("journal.db")).unwrap();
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
            evohime_local_storage::workspace_sets_store::bind_run(
                database.connection(),
                &task,
                &set.id,
                set.version,
                &serde_json::to_vec(&pinned).unwrap(),
                1,
            )
            .unwrap();
        }
        let prompt =
            "Read notes.txt in the reference folder and then notes.txt in the primary folder.";
        journal
            .accept_conversation_message(
                chat,
                &crate::task_memory::project_scope_id(&primary.to_string_lossy()),
                &task,
                "message-ref",
                prompt,
            )
            .await
            .unwrap();
        let provider = MockProvider::with_tool_call_sequence(
            "mock",
            vec![
                ChatResult {
                    content: String::new(),
                    thinking: None,
                    tool_calls: vec![NativeToolCall {
                        id: "reference-1".into(),
                        name: "read".into(),
                        arguments: r#"{"path":"notes.txt","root_id":"ref-data"}"#.into(),
                    }],
                    usage: None,
                },
                ChatResult {
                    content: String::new(),
                    thinking: None,
                    tool_calls: vec![NativeToolCall {
                        id: "primary-1".into(),
                        name: "read".into(),
                        arguments: r#"{"path":"notes.txt"}"#.into(),
                    }],
                    usage: None,
                },
                ChatResult {
                    content: "done".into(),
                    ..ChatResult::default()
                },
            ],
        );
        // Инициализируем тот же подписыватель квитанций, который подключает production Core.
        let receipt_keys = Arc::new(evohime_receipts::key_lifecycle::ReceiptKeyManager::new(
            temp.path(),
        ));
        {
            let mut db = journal.database().lock().await;
            receipt_keys
                .startup_with_database(db.connection_mut())
                .expect("receipt keys initialize");
        }
        let agent = ToolAgent::new(
            Arc::new(ModelGateway::from_provider(Arc::new(provider))),
            Arc::new(ToolRegistry::bootstrap()),
        )
        .with_journal(journal)
        .with_receipt_keys(receipt_keys);
        let (tx, mut rx) = tokio::sync::mpsc::channel(1024);
        let result = agent
            .execute_in_conversation(
                task,
                prompt.into(),
                primary,
                crate::ConversationExecutionContext {
                    conversation_id: Some(chat.into()),
                    session_binding: Some(crate::SessionBinding {
                        permission_mode: Some(PermissionMode::Allow),
                        pinned_workspace: Some(pinned),
                        ..Default::default()
                    }),
                    ..Default::default()
                },
                CancellationToken::new(),
                EventSink::new(tx),
            )
            .await;
        let mut reference_observed = false;
        let mut primary_observed = false;
        let mut read_outputs = Vec::new();
        while let Ok(event) = rx.try_recv() {
            if let CoreEvent::ToolOutput {
                tool_name, output, ..
            } = event
            {
                if tool_name == "read" {
                    read_outputs.push(output.clone());
                    assert!(
                        !output.contains("reference-marker"),
                        "reference body leaked to shared ToolOutput"
                    );
                    if output.contains("reference_resource") && output.contains("ref-data") {
                        assert!(output.contains(&crate::sha256_hex(b"reference-marker")));
                        reference_observed = true;
                    }
                    if output.contains("primary-marker") {
                        primary_observed = true;
                    }
                }
            }
        }
        assert!(
            reference_observed,
            "root-qualified reference receipt not observed: result={result:?}; outputs={read_outputs:?}"
        );
        assert!(
            primary_observed,
            "same-name primary read was lost or replaced by reference evidence: result={result:?}; outputs={read_outputs:?}"
        );
    }

    #[test]
    fn reread_after_partial_window_is_not_no_progress() {
        std::thread::Builder::new()
            .name("evohime-read-coverage-partial-test".into())
            .stack_size(32 * 1024 * 1024)
            .spawn(|| {
                tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                    .expect("test runtime builds")
                    .block_on(reread_after_partial_window_is_not_no_progress_inner());
            })
            .expect("test thread starts")
            .join()
            .expect("test thread completes");
    }

    async fn reread_after_partial_window_is_not_no_progress_inner() {
        let workspace = std::env::temp_dir().join(format!(
            "evohime-read-coverage-partial-{}",
            std::process::id()
        ));
        let _ = std::fs::create_dir_all(&workspace);
        let body = (1..=600)
            .map(|line| format!("line {line}"))
            .collect::<Vec<_>>()
            .join("\n");
        std::fs::write(workspace.join("big.txt"), &body).expect("fixture writes");
        let provider = MockProvider::with_tool_call_sequence(
            "mock",
            vec![
                ChatResult {
                    content: String::new(),
                    thinking: None,
                    tool_calls: vec![NativeToolCall {
                        id: "read-1".into(),
                        name: "read".into(),
                        arguments: r#"{"path":"big.txt"}"#.into(),
                    }],
                    usage: None,
                },
                ChatResult {
                    content: String::new(),
                    thinking: None,
                    tool_calls: vec![NativeToolCall {
                        id: "read-2".into(),
                        name: "read".into(),
                        arguments: r#"{"path":"big.txt","offset":201,"limit":200}"#.into(),
                    }],
                    usage: None,
                },
                ChatResult {
                    content: "итог".into(),
                    ..ChatResult::default()
                },
            ],
        );
        let agent = ToolAgent::new(
            Arc::new(ModelGateway::from_provider(Arc::new(provider))),
            Arc::new(ToolRegistry::bootstrap()),
        );
        let (event_tx, mut receiver) = tokio::sync::mpsc::channel(256);
        let events = EventSink::new(event_tx);
        let result = agent
            .run_once(
                "task-read-coverage-partial",
                "прочитай big.txt целиком и скажи, что внутри",
                &workspace,
                &events,
            )
            .await
            .expect("partial window task completes");
        assert_eq!(result, "итог");
        let mut successful_reads = 0_usize;
        let mut no_progress_reject = false;
        while let Ok(event) = receiver.try_recv() {
            match event {
                CoreEvent::ToolStarted { tool_name, .. } if tool_name == "read" => {
                    successful_reads += 1;
                }
                CoreEvent::ToolOutput { output, .. }
                    if output.contains("уже прочитан в текущей задаче") =>
                {
                    no_progress_reject = true;
                }
                _ => {}
            }
        }
        // The first read returned lines 1-200 (default window); the next-page
        // read of lines 201-400 is a different, uncovered range and must run.
        assert_eq!(
            successful_reads, 2,
            "a next-page read of an uncovered range must execute, got {successful_reads}"
        );
        assert!(
            !no_progress_reject,
            "partial overlap must not be typed as no-progress"
        );
        let _ = std::fs::remove_dir_all(workspace);
    }

    #[test]
    fn reread_after_edit_executes_and_returns_the_new_content() {
        std::thread::Builder::new()
            .name("evohime-read-coverage-edit-test".into())
            .stack_size(32 * 1024 * 1024)
            .spawn(|| {
                tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                    .expect("test runtime builds")
                    .block_on(reread_after_edit_executes_and_returns_the_new_content_inner());
            })
            .expect("test thread starts")
            .join()
            .expect("test thread completes");
    }

    async fn reread_after_edit_executes_and_returns_the_new_content_inner() {
        let workspace =
            std::env::temp_dir().join(format!("evohime-read-coverage-edit-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&workspace);
        std::fs::write(workspace.join("a.txt"), "alpha\nbeta\ngamma").expect("fixture writes");
        let provider = MockProvider::with_tool_call_sequence(
            "mock",
            vec![
                ChatResult {
                    content: String::new(),
                    thinking: None,
                    tool_calls: vec![NativeToolCall {
                        id: "read-1".into(),
                        name: "read".into(),
                        arguments: r#"{"path":"a.txt"}"#.into(),
                    }],
                    usage: None,
                },
                ChatResult {
                    content: String::new(),
                    thinking: None,
                    tool_calls: vec![NativeToolCall {
                        id: "edit-1".into(),
                        name: "edit".into(),
                        arguments:
                            r#"{"path":"a.txt","old_text":"beta","new_text":"beta changed"}"#.into(),
                    }],
                    usage: None,
                },
                ChatResult {
                    content: String::new(),
                    thinking: None,
                    tool_calls: vec![NativeToolCall {
                        id: "read-2".into(),
                        name: "read".into(),
                        arguments: r#"{"path":"a.txt"}"#.into(),
                    }],
                    usage: None,
                },
                ChatResult {
                    content: "итог".into(),
                    ..ChatResult::default()
                },
            ],
        );
        let permissions = PermissionEngine::new();
        // The fixture must apply a real edit, not pause on an approval prompt.
        permissions.set_all_modes(PermissionMode::Allow).await;
        let agent = ToolAgent::new(
            Arc::new(ModelGateway::from_provider(Arc::new(provider))),
            Arc::new(ToolRegistry::bootstrap_with_permissions(permissions)),
        );
        let (event_tx, mut receiver) = tokio::sync::mpsc::channel(256);
        let events = EventSink::new(event_tx);
        let result = agent
            .run_once(
                "task-read-coverage-edit",
                "исправь beta в a.txt и перечитай файл",
                &workspace,
                &events,
            )
            .await
            .expect("post-edit re-read task completes");
        assert_eq!(result, "итог");
        let mut read_executions = 0_usize;
        let mut edit_executions = 0_usize;
        let mut saw_new_content = false;
        let mut stale_pointer = false;
        while let Ok(event) = receiver.try_recv() {
            match event {
                CoreEvent::ToolStarted { tool_name, .. } if tool_name == "read" => {
                    read_executions += 1;
                }
                CoreEvent::ToolStarted { tool_name, .. } if tool_name == "edit" => {
                    edit_executions += 1;
                }
                CoreEvent::ToolOutput { output, .. } => {
                    if output.contains("beta changed") {
                        saw_new_content = true;
                    }
                    if output.contains("предыдущий результат получен на шаг")
                    {
                        stale_pointer = true;
                    }
                }
                _ => {}
            }
        }
        // The edit resets coverage for the changed path and updates the
        // observed revision, so the verification read must execute and return
        // the edited file, never the pre-edit pointer.
        assert_eq!(edit_executions, 1, "the fixture edit must execute");
        assert_eq!(
            read_executions, 2,
            "the verification read after the edit must execute, got {read_executions}"
        );
        assert!(
            saw_new_content,
            "the post-edit read must return the new file content"
        );
        assert!(
            !stale_pointer,
            "a changed file must never be answered with a stale previous-result pointer"
        );
        let persisted =
            std::fs::read_to_string(workspace.join("a.txt")).expect("edited file reads");
        assert!(persisted.contains("beta changed"));
        let _ = std::fs::remove_dir_all(workspace);
    }

    #[test]
    fn recovers_from_workspace_boundary_denial_without_widening_access() {
        std::thread::Builder::new()
            .name("evohime-workspace-boundary-recovery-test".into())
            .stack_size(16 * 1024 * 1024)
            .spawn(|| {
                tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                    .expect("test runtime builds")
                    .block_on(
                        recovers_from_workspace_boundary_denial_without_widening_access_inner(),
                    );
            })
            .expect("test thread starts")
            .join()
            .expect("test thread completes");
    }

    async fn recovers_from_workspace_boundary_denial_without_widening_access_inner() {
        let workspace = tempfile::tempdir().expect("workspace tempdir");
        std::fs::write(workspace.path().join("inside.txt"), "inside workspace")
            .expect("fixture writes");

        let provider = MockProvider::with_tool_call_sequence(
            "mock",
            vec![
                ChatResult {
                    content: String::new(),
                    thinking: None,
                    tool_calls: vec![NativeToolCall {
                        id: "call-1".into(),
                        name: "list_dir".into(),
                        arguments: r#"{"path":"."}"#.into(),
                    }],
                    usage: None,
                },
                ChatResult {
                    content: String::new(),
                    thinking: None,
                    tool_calls: vec![NativeToolCall {
                        id: "call-2".into(),
                        name: "list_dir".into(),
                        arguments: r#"{"path":".."}"#.into(),
                    }],
                    usage: None,
                },
                ChatResult {
                    content: String::new(),
                    thinking: None,
                    tool_calls: vec![NativeToolCall {
                        id: "call-3".into(),
                        name: "read".into(),
                        arguments: r#"{"path":"inside.txt"}"#.into(),
                    }],
                    usage: None,
                },
                ChatResult {
                    content: "completed inside the workspace".into(),
                    ..ChatResult::default()
                },
            ],
        );
        let permissions = PermissionEngine::new();
        permissions.set_all_modes(PermissionMode::Allow).await;
        let agent = ToolAgent::new(
            Arc::new(ModelGateway::from_provider(Arc::new(provider))),
            Arc::new(ToolRegistry::bootstrap_with_permissions(permissions)),
        );
        let (event_tx, mut receiver) = tokio::sync::mpsc::channel(64);
        let events = EventSink::new(event_tx);

        let result = agent
            .run_once(
                "task-boundary-recovery",
                "inspect the selected workspace",
                workspace.path(),
                &events,
            )
            .await
            .expect("task recovers inside the workspace");

        assert_eq!(result, "completed inside the workspace");
        let mut observed = Vec::new();
        while let Ok(event) = receiver.try_recv() {
            observed.push(event);
        }
        let boundary_rejection = observed
            .iter()
            .position(|event| {
                matches!(
                    event,
                    CoreEvent::ToolOutput { tool_name, output, .. }
                        if tool_name == "list_dir" && output.contains("workspace boundary denied")
                )
            })
            .expect("sandbox boundary rejection is reported");
        let retry_success = observed
            .iter()
            .position(|event| {
                matches!(
                    event,
                    CoreEvent::ToolOutput { tool_name, output, .. }
                        if tool_name == "read" && output.contains("inside workspace")
                )
            })
            .expect("model retries with an in-workspace file");
        let completed = observed
            .iter()
            .position(|event| {
                matches!(
                    event,
                    CoreEvent::TaskCompleted { final_message, .. }
                        if final_message == "completed inside the workspace"
                )
            })
            .expect("task completes after safe retry");
        assert!(boundary_rejection < retry_success && retry_success < completed);
    }

    /// Regression: the shell is fed by pushing the journal tail whenever an
    /// event arrives. Waiting on the broadcast raced the journal writer, so the
    /// tail was read before the event landed and the last event of a task —
    /// the one saying it finished — was never sent.
    #[tokio::test]
    async fn journal_signal_arrives_after_the_event_is_readable() {
        let path =
            std::env::temp_dir().join(format!("evohime-core-signal-{}.db", std::process::id()));
        let _ = std::fs::remove_file(&path);
        let journal = EventJournal::open(&path).expect("journal opens");
        let (coordinator, _events) = TaskCoordinator::new_with_journal(64, None, journal.clone());
        let mut journalled = coordinator.journalled();

        coordinator
            .dispatch(CoreCommand::StartTask {
                task_id: "task-signal".into(),
                prompt: "persist me".into(),
                workspace_root: None,
                hive_project_root: None,
                hive_project_id: None,
                preferred_route_hint: None,
                conversation: None,
                goal_id: None,
                session_binding: None,
            })
            .await
            .expect("command dispatches");

        // The signal must not fire before the event can be read back.
        journalled.changed().await.expect("journal signals");
        let sequence = *journalled.borrow_and_update();
        let batch = journal
            .replay_bounded(sequence as i64 - 1, 16)
            .await
            .expect("tail reads");
        assert!(
            batch
                .events
                .iter()
                .any(|record| record.task_id == "task-signal"),
            "event must be readable when its sequence is announced"
        );
        let _ = std::fs::remove_file(&path);
    }

    #[tokio::test]
    async fn coordinator_passes_prior_chat_history_to_task_executor() {
        struct HistoryExecutor(tokio::sync::mpsc::UnboundedSender<Vec<ChatMessage>>);

        impl TaskExecutor for HistoryExecutor {
            fn execute(
                &self,
                _task_id: String,
                _prompt: String,
                _cancellation: CancellationToken,
                _events: EventSink,
            ) -> BoxFuture<'static, Result<String, AgentRunError>> {
                Box::pin(async { Ok("done".into()) })
            }

            fn execute_in_conversation(
                &self,
                _task_id: String,
                _prompt: String,
                _workspace_root: std::path::PathBuf,
                context: crate::ConversationExecutionContext,
                _cancellation: CancellationToken,
                _events: EventSink,
            ) -> BoxFuture<'static, Result<String, AgentRunError>> {
                let _ = self.0.send(context.history);
                Box::pin(async { Ok("done".into()) })
            }
        }

        let path = std::env::temp_dir().join(format!(
            "evohime-core-chat-history-{}.db",
            uuid::Uuid::new_v4()
        ));
        let journal = EventJournal::open(&path).expect("journal opens");
        let (prior, _) = journal
            .accept_conversation_message(
                "conversation-history",
                "workspace-1",
                "task-prior",
                "client-prior",
                "earlier question",
            )
            .await
            .expect("prior message is accepted");
        journal
            .record(&CoreEvent::TaskCompleted {
                task_id: prior.task_id,
                final_message: "earlier answer".into(),
                terminal_status: None,
            })
            .await
            .expect("prior answer is persisted");
        let (current, _) = journal
            .accept_conversation_message(
                "conversation-history",
                "workspace-1",
                "task-current",
                "client-current",
                "current request",
            )
            .await
            .expect("current message is accepted");
        let (history_tx, mut history_rx) = tokio::sync::mpsc::unbounded_channel();
        let (coordinator, _events) = TaskCoordinator::new_with_journal(
            8,
            Some(Arc::new(HistoryExecutor(history_tx))),
            journal,
        );

        coordinator
            .dispatch(CoreCommand::StartTask {
                task_id: "task-current".into(),
                prompt: "current request".into(),
                workspace_root: None,
                hive_project_root: None,
                hive_project_id: None,
                preferred_route_hint: None,
                conversation: Some(crate::ConversationTaskContext {
                    conversation_id: "conversation-history".into(),
                    before_sequence: current.event.sequence,
                }),
                goal_id: None,
                session_binding: None,
            })
            .await
            .expect("task dispatches");

        let history = tokio::time::timeout(std::time::Duration::from_secs(2), history_rx.recv())
            .await
            .expect("executor receives history")
            .expect("history channel stays open");
        assert_eq!(history.len(), 2);
        assert_eq!(history[0].role, ChatRole::User);
        assert_eq!(history[0].content, "earlier question");
        assert_eq!(history[1].role, ChatRole::Assistant);
        assert_eq!(history[1].content, "earlier answer");
    }

    /// Regression: the workspace index status command must reach the
    /// workspace coordinator domain. Routing it through the capabilities
    /// runtime used to hit its `unreachable!` arm, drop the response, and
    /// permanently kill the coordinator worker used by the shell.
    #[tokio::test]
    async fn index_status_command_is_routed_to_the_workspace_handler() {
        let path = std::env::temp_dir().join(format!(
            "evohime-core-index-status-{}.db",
            uuid::Uuid::new_v4()
        ));
        let journal = EventJournal::open(&path).expect("journal opens");
        let (coordinator, _events) = TaskCoordinator::new_with_journal(8, None, journal);
        let (reply, response) = tokio::sync::oneshot::channel();

        coordinator
            .dispatch(CoreCommand::GetIndexStatus {
                workspace_path: std::env::current_dir()
                    .expect("current directory")
                    .to_string_lossy()
                    .into_owned(),
                reply,
            })
            .await
            .expect("command dispatches");

        let payload = response
            .await
            .expect("workspace handler replies")
            .expect("index status succeeds");
        let projection: serde_json::Value =
            serde_json::from_slice(&payload).expect("index status is valid json");
        assert_eq!(projection["status"]["status"], "not_indexed");

        let _ = std::fs::remove_file(path);
    }

    /// Regression: plan review recorded its progress straight into the journal.
    /// The events were durable, but the pipe server flushes its tail only on the
    /// `journalled` signal, so the shell saw nothing and a running review looked
    /// frozen. Emitted events must both persist and raise the signal.
    #[tokio::test]
    async fn emitted_events_reach_the_journal_signal() {
        let path =
            std::env::temp_dir().join(format!("evohime-core-emit-{}.db", std::process::id()));
        let _ = std::fs::remove_file(&path);
        let journal = EventJournal::open(&path).expect("journal opens");
        let (coordinator, _events) = TaskCoordinator::new_with_journal(64, None, journal.clone());
        let mut journalled = coordinator.journalled();

        coordinator
            .emit(CoreEvent::ReviewProgress {
                review_id: "review-emit".into(),
                stage: "reviewers".into(),
                status: "working".into(),
                model: Some("model-a".into()),
                completed: 0,
                total: 2,
            })
            .await;

        journalled.changed().await.expect("journal signals");
        let sequence = *journalled.borrow_and_update();
        let batch = journal
            .replay_bounded(sequence as i64 - 1, 16)
            .await
            .expect("tail reads");
        assert!(
            batch
                .events
                .iter()
                .any(|record| record.task_id == "review-emit"
                    && record.event_type == "review.progress"),
            "an emitted review event must be readable when its sequence is announced"
        );
        let _ = std::fs::remove_file(&path);
    }

    #[tokio::test]
    async fn journals_core_events_and_replays_after_a_sequence() {
        let path =
            std::env::temp_dir().join(format!("evohime-core-journal-{}.db", std::process::id()));
        let _ = std::fs::remove_file(&path);
        let journal = EventJournal::open(&path).expect("journal opens");
        let first = journal
            .record(&CoreEvent::TaskStarted {
                task_id: "task-journal".into(),
                prompt: evohime_model_provenance::OMITTED_MESSAGE_MARKER.into(),
            })
            .await
            .expect("event records");
        journal
            .record(&CoreEvent::TaskCompleted {
                task_id: "task-journal".into(),
                final_message: "done".into(),
                terminal_status: None,
            })
            .await
            .expect("second event records");
        let replay = journal.replay(first, 10).await.expect("events replay");
        assert_eq!(replay.len(), 1);
        assert_eq!(replay[0].event_type, "task.completed");
        assert_eq!(replay[0].task_id, "task-journal");
        let started = journal.replay(0, 1).await.expect("started event replays");
        assert_eq!(started.len(), 1);
        assert!(!String::from_utf8_lossy(&started[0].payload).contains("persist me"));
        journal
            .record_audit(
                "run-journal",
                "build.applied",
                br#"{"snapshot_id":"snap-1"}"#,
            )
            .await
            .expect("audit records");
        let audit = journal
            .task_history("run-journal", 10)
            .await
            .expect("audit reads");
        assert_eq!(audit.len(), 1);
        assert_eq!(audit[0].event_type, "build.applied");
        assert_eq!(audit[0].payload, br#"{"snapshot_id":"snap-1"}"#);
        let _ = std::fs::remove_file(path);
    }

    #[tokio::test]
    async fn replay_gap_ignores_numbering_holes_inside_the_retained_window() {
        let path = std::env::temp_dir().join(format!(
            "evohime-core-journal-gap-{}.db",
            std::process::id()
        ));
        let _ = std::fs::remove_file(&path);
        let journal = EventJournal::open(&path).expect("journal opens");
        let first = journal
            .record(&CoreEvent::TaskStarted {
                task_id: "task-gap".into(),
                prompt: evohime_model_provenance::OMITTED_MESSAGE_MARKER.into(),
            })
            .await
            .expect("first event records");
        let second = journal
            .record(&CoreEvent::TaskCompleted {
                task_id: "task-gap".into(),
                final_message: "done".into(),
                terminal_status: None,
            })
            .await
            .expect("second event records");
        {
            // Retention removes expired ambient rows and leaves a hole behind.
            let database = journal.database().lock().await;
            database
                .connection()
                .execute("DELETE FROM events WHERE sequence_id = ?1", [first])
                .expect("retention delete");
        }

        let at_hole = journal
            .replay_bounded(first, 16)
            .await
            .expect("hole replay reads");
        assert!(
            !at_hole.gap_detected,
            "a retention hole must not be reported as lost history"
        );
        assert_eq!(at_hole.first_available_sequence, Some(second));
        assert_eq!(at_hole.events.len(), 1);

        let inside_retained = journal
            .replay_bounded(second, 16)
            .await
            .expect("inside replay reads");
        assert!(!inside_retained.gap_detected);

        let lost_start = journal
            .replay_bounded(0, 16)
            .await
            .expect("lost start replay reads");
        assert!(lost_start.gap_detected, "a cursor below retention is a gap");
        assert_eq!(lost_start.first_available_sequence, Some(second));
        let _ = std::fs::remove_file(path);
    }

    #[tokio::test]
    async fn persists_permission_audit_through_runtime_sink() {
        let path = std::env::temp_dir().join(format!(
            "evohime-core-permission-audit-{}.db",
            std::process::id()
        ));
        let _ = std::fs::remove_file(&path);
        let journal = EventJournal::open(&path).expect("journal opens");
        let tools = Arc::new(ToolRegistry::bootstrap());
        let sink = super::attach_permission_audit_sink(journal.clone(), &tools).await;
        let task_id = uuid::Uuid::new_v4();
        let request = tools
            .permissions()
            .create_approval(
                task_id,
                "write",
                evohime_permissions::Permission::FilesystemWrite,
                "notes.txt",
            )
            .await;
        tools
            .permissions()
            .resolve(request.id, false)
            .await
            .expect("approval resolves");

        let mut history = Vec::new();
        for _ in 0..20 {
            history = journal
                .task_history(&task_id.to_string(), 10)
                .await
                .expect("audit reads");
            if history.len() == 2 {
                break;
            }
            tokio::task::yield_now().await;
        }
        assert_eq!(history.len(), 2);
        assert!(history
            .iter()
            .all(|entry| entry.event_type == "approval.audit"));
        let payload: serde_json::Value =
            serde_json::from_slice(&history[1].payload).expect("audit payload is JSON");
        assert_eq!(payload["approval_id"], request.id.to_string());
        assert_eq!(payload["decision"], "denied");

        sink.abort();
        let _ = std::fs::remove_file(path);
    }

    #[tokio::test]
    async fn coordinator_journal_captures_lifecycle_events() {
        let path = std::env::temp_dir().join(format!(
            "evohime-core-coordinator-{}.db",
            std::process::id()
        ));
        let _ = std::fs::remove_file(&path);
        let journal = EventJournal::open(&path).expect("journal opens");
        let (coordinator, mut events) = TaskCoordinator::new_with_journal(8, None, journal.clone());
        coordinator
            .dispatch(CoreCommand::StartTask {
                task_id: "task-persisted".into(),
                prompt: "persist lifecycle".into(),
                workspace_root: None,
                hive_project_root: None,
                hive_project_id: None,
                preferred_route_hint: None,
                conversation: None,
                goal_id: None,
                session_binding: None,
            })
            .await
            .expect("start dispatches");
        let _ = events.recv().await.expect("started event");
        coordinator
            .dispatch(CoreCommand::StopTask {
                task_id: "task-persisted".into(),
            })
            .await
            .expect("stop dispatches");
        let _ = events.recv().await.expect("routing trace event");
        let _ = events.recv().await.expect("stopped event");
        let mut replay = Vec::new();
        for _ in 0..20 {
            replay = journal.replay(0, 10).await.expect("replay works");
            if replay.len() >= 5 {
                break;
            }
            tokio::task::yield_now().await;
        }
        assert_eq!(replay.len(), 5);
        let event_types = replay
            .iter()
            .map(|event| event.event_type.as_str())
            .collect::<Vec<_>>();
        assert_eq!(
            event_types
                .iter()
                .filter(|event| **event == "task.started")
                .count(),
            1
        );
        assert_eq!(
            event_types
                .iter()
                .filter(|event| **event == "task.checkpoint.saved")
                .count(),
            2
        );
        assert_eq!(
            event_types
                .iter()
                .filter(|event| **event == "routing.terminal")
                .count(),
            1
        );
        assert_eq!(
            event_types
                .iter()
                .filter(|event| **event == "task.stopped")
                .count(),
            1
        );
        let _ = std::fs::remove_file(path);
    }

    #[tokio::test]
    async fn bounded_event_queue_preserves_a_fast_stream_and_final_state() {
        struct FloodExecutor;

        impl TaskExecutor for FloodExecutor {
            fn execute(
                &self,
                task_id: String,
                _prompt: String,
                _cancellation: CancellationToken,
                events: EventSink,
            ) -> BoxFuture<'static, Result<String, AgentRunError>> {
                Box::pin(async move {
                    for index in 0..64 {
                        events
                            .send(CoreEvent::ToolOutput {
                                task_id: task_id.clone(),
                                tool_name: "slow-store-probe".into(),
                                output: format!("event-{index}"),
                            })
                            .await
                            .expect("bounded queue remains connected");
                    }
                    events
                        .send(CoreEvent::TaskCompleted {
                            task_id,
                            final_message: "final state".into(),
                            terminal_status: None,
                        })
                        .await
                        .expect("final event enters the durable queue");
                    Ok("final state".into())
                })
            }
        }

        let path = std::env::temp_dir().join(format!(
            "evohime-core-bounded-events-{}.db",
            std::process::id()
        ));
        let _ = std::fs::remove_file(&path);
        let journal = EventJournal::open(&path).expect("journal opens");
        let (coordinator, _notifications) =
            TaskCoordinator::new_with_journal(1, Some(Arc::new(FloodExecutor)), journal.clone());
        let mut journalled = coordinator.journalled();
        coordinator
            .dispatch(CoreCommand::StartTask {
                task_id: "task-bounded-events".into(),
                prompt: "flood".into(),
                workspace_root: None,
                hive_project_root: None,
                hive_project_id: None,
                preferred_route_hint: None,
                conversation: None,
                goal_id: None,
                session_binding: None,
            })
            .await
            .expect("task dispatches");

        let replay = tokio::time::timeout(std::time::Duration::from_secs(60), async {
            loop {
                let replay = journal.replay(0, 256).await.expect("journal replays");
                let has_all_outputs = replay
                    .iter()
                    .filter(|record| record.event_type == "tool.output")
                    .count()
                    >= 64;
                let has_final_state = replay.iter().any(|record| {
                    record.event_type == "task.completed"
                        && String::from_utf8_lossy(&record.payload).contains("final state")
                });
                if has_all_outputs && has_final_state {
                    break replay;
                }
                journalled
                    .changed()
                    .await
                    .expect("journal worker remains alive");
            }
        })
        .await
        .expect("journal worker records the complete stream");
        assert!(
            replay
                .iter()
                .filter(|record| record.event_type == "tool.output")
                .count()
                >= 64,
            "all events must reach the journal even when notifications lag"
        );
        let _ = std::fs::remove_file(path);
    }

    #[tokio::test]
    async fn bounded_event_sink_waits_for_a_slow_durable_consumer() {
        let (sender, mut receiver) = tokio::sync::mpsc::channel(1);
        let events = EventSink::new(sender);
        events
            .send(CoreEvent::TaskStarted {
                task_id: "slow-consumer".into(),
                prompt: evohime_model_provenance::OMITTED_MESSAGE_MARKER.into(),
            })
            .await
            .expect("first event enters the bounded queue");

        let consumer = tokio::spawn(async move {
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
            while receiver.recv().await.is_some() {
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
        });
        let started = std::time::Instant::now();
        events
            .send(CoreEvent::TaskCompleted {
                task_id: "slow-consumer".into(),
                final_message: "second".into(),
                terminal_status: None,
            })
            .await
            .expect("second event enters the bounded queue");
        events
            .send(CoreEvent::TaskStopped {
                task_id: "slow-consumer".into(),
            })
            .await
            .expect("third event waits for durable consumer capacity");
        assert!(
            started.elapsed() >= std::time::Duration::from_millis(40),
            "a full queue must apply backpressure instead of dropping the event"
        );
        drop(events);
        consumer.await.expect("slow consumer completes");
    }

    #[tokio::test]
    async fn persistence_failure_is_retained_and_not_silent() {
        let (coordinator, mut notifications) = TaskCoordinator::new(2);
        coordinator.record_test_audit_failure().await;

        let event = notifications.recv().await.expect("failure notification");
        assert!(matches!(
            event,
            CoreEvent::EventPersistenceFailed { source, .. } if source == "audit"
        ));
        assert!(coordinator
            .persistence_error()
            .await
            .is_some_and(|error| error.starts_with("audit:")));
    }

    #[tokio::test]
    async fn journal_persistence_failure_does_not_deadlock_coordinator() {
        let path = std::env::temp_dir().join(format!(
            "evohime-core-journal-failure-{}.db",
            std::process::id()
        ));
        let _ = std::fs::remove_file(&path);
        let journal = EventJournal::open(&path).expect("journal opens");
        {
            let mut database = journal.database.lock().await;
            database
                .connection_mut()
                .execute_batch("DROP TABLE events")
                .expect("test removes journal table");
        }
        let (coordinator, mut notifications) = TaskCoordinator::new_with_journal(2, None, journal);

        coordinator
            .emit(CoreEvent::TaskStarted {
                task_id: "journal-failure".into(),
                prompt: evohime_model_provenance::OMITTED_MESSAGE_MARKER.into(),
            })
            .await;

        let event = tokio::time::timeout(std::time::Duration::from_secs(1), notifications.recv())
            .await
            .expect("journal failure is reported without deadlock")
            .expect("failure notification is sent");
        assert!(matches!(
            event,
            CoreEvent::EventPersistenceFailed { source, .. } if source == "journal"
        ));
        assert!(coordinator
            .persistence_error()
            .await
            .is_some_and(|error| error.starts_with("journal:")));
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn approval_denied_outcome_has_ok_false() {
        let outcome =
            recovery::ToolOutcome::denied_by_user("approval denied: mutation not performed");
        // Critical: denied_by_user must set ok to false, so mutation_done remains unchanged
        assert!(
            !outcome.ok,
            "denied_by_user must set ok: false to prevent false success"
        );
        assert_eq!(outcome.output, "approval denied: mutation not performed");
        assert!(matches!(
            outcome.kind,
            Some(recovery::ToolFailureKind::Denied(
                recovery::DenialSource::User
            ))
        ));
    }

    #[test]
    fn before_commit_hook_event_is_valid() {
        let context_order = observability::ContextOrder::capture(
            ["system", "user", "assistant", "tool"]
                .into_iter()
                .map(String::from),
        )
        .unwrap();
        let payload = observability::HookPayload::new([
            ("tool_name".into(), "git_commit".to_owned()),
            ("iteration".into(), "3".to_owned()),
        ])
        .unwrap();
        let event = observability::HookEvent::new(
            observability::HookName::BeforeCommit,
            "event-1",
            "task-1",
            1,
            observability::PolicyDecision::Observe,
            context_order,
            payload,
        )
        .unwrap();
        assert_eq!(event.hook, observability::HookName::BeforeCommit);
        assert_eq!(event.task_id, "task-1");
        let json = event.to_deterministic_json().unwrap();
        assert!(json.contains("\"hook\":\"before_commit\""));
    }

    #[test]
    fn after_task_hook_event_is_valid() {
        let context_order = observability::ContextOrder::capture(
            ["system", "user", "assistant", "tool"]
                .into_iter()
                .map(String::from),
        )
        .unwrap();
        let payload = observability::HookPayload::new([
            ("status".into(), "exceeded_iteration_limit".to_owned()),
            ("mutation_done".into(), "true".to_owned()),
            ("verification_done".into(), "false".to_owned()),
            ("commit_done".into(), "false".to_owned()),
        ])
        .unwrap();
        let event = observability::HookEvent::new(
            observability::HookName::AfterTask,
            "event-2",
            "task-1",
            2,
            observability::PolicyDecision::Allow,
            context_order,
            payload,
        )
        .unwrap();
        assert_eq!(event.hook, observability::HookName::AfterTask);
        assert_eq!(event.task_id, "task-1");
        let json = event.to_deterministic_json().unwrap();
        assert!(json.contains("\"hook\":\"after_task\""));
        assert!(json.contains("\"status\":\"exceeded_iteration_limit\""));
    }

    #[test]
    fn observability_hooks_cover_all_gate_points() {
        // Verify that all hook types are accessible and serializable
        for hook in [
            observability::HookName::BeforeContext,
            observability::HookName::BeforeTool,
            observability::HookName::AfterTool,
            observability::HookName::BeforeCommit,
            observability::HookName::AfterTask,
        ] {
            let context_order = observability::ContextOrder::capture(
                ["system", "user", "assistant", "tool"]
                    .into_iter()
                    .map(String::from),
            )
            .unwrap();
            let payload =
                observability::HookPayload::new([("hook_name".into(), format!("{hook:?}"))])
                    .unwrap();
            let event = observability::HookEvent::new(
                hook,
                "e1",
                "t1",
                1,
                observability::PolicyDecision::Allow,
                context_order,
                payload,
            )
            .unwrap();
            let json = event.to_deterministic_json().unwrap();
            assert!(!json.is_empty());
            assert!(json.len() <= observability::MAX_EVENT_BYTES);
        }
    }

    #[tokio::test]
    async fn session_binding_isolates_parallel_providers_and_models() {
        use crate::{ConversationExecutionContext, SelectedModel, SessionBinding};
        use evohime_model_gateway::{
            providers::{ChatFuture, ChatMessage, ModelProvider, ProviderKind, TokenStream},
            tools::{ChatResult, ToolSpec},
        };

        struct RouteRecorder {
            kind: ProviderKind,
            default_model: String,
            seen: Arc<std::sync::Mutex<Vec<Option<String>>>>,
            delay_ms: u64,
        }

        impl ModelProvider for RouteRecorder {
            fn kind(&self) -> ProviderKind {
                self.kind
            }

            fn model_name(&self) -> &str {
                &self.default_model
            }

            fn base_url(&self) -> &str {
                "https://example.invalid/v1"
            }

            fn stream_chat(&self, _messages: &[ChatMessage]) -> TokenStream {
                Box::pin(futures_util::stream::empty())
            }

            fn chat_with_tools(
                &self,
                model: Option<&str>,
                _messages: &[ChatMessage],
                _tools: &[ToolSpec],
            ) -> ChatFuture {
                let seen = self.seen.clone();
                let recorded = model.map(str::to_owned);
                let delay_ms = self.delay_ms;
                Box::pin(async move {
                    if delay_ms > 0 {
                        tokio::time::sleep(std::time::Duration::from_millis(delay_ms)).await;
                    }
                    seen.lock().expect("lock").push(recorded);
                    Ok(ChatResult {
                        content: "done".into(),
                        thinking: None,
                        tool_calls: Vec::new(),
                        usage: None,
                    })
                })
            }
        }

        let seen_default = Arc::new(std::sync::Mutex::new(Vec::new()));
        let seen_alt = Arc::new(std::sync::Mutex::new(Vec::new()));
        let mut routes: std::collections::HashMap<String, Arc<dyn ModelProvider>> =
            std::collections::HashMap::new();
        routes.insert(
            "default".into(),
            Arc::new(RouteRecorder {
                kind: ProviderKind::LiteRouter,
                default_model: "default-base".into(),
                seen: seen_default.clone(),
                delay_ms: 40,
            }),
        );
        routes.insert(
            "alt".into(),
            Arc::new(RouteRecorder {
                kind: ProviderKind::OpenAICompatible,
                default_model: "alt-base".into(),
                seen: seen_alt.clone(),
                delay_ms: 40,
            }),
        );
        let gateway = Arc::new(ModelGateway::from_routes("default", routes).expect("gateway"));
        let selected_model = SelectedModel::default();
        selected_model.set("global-initial");
        let agent = ToolAgent::new(gateway, Arc::new(ToolRegistry::bootstrap()))
            .with_selected_model(selected_model.clone());
        let workspace = std::env::temp_dir().join(format!(
            "evohime-session-isolation-models-{}",
            uuid::Uuid::new_v4()
        ));
        std::fs::create_dir_all(&workspace).expect("create workspace");
        let (tx, _rx) = tokio::sync::mpsc::channel(32);

        let fut_a = agent.execute_in_conversation(
            "task-a".into(),
            "hello a".into(),
            workspace.clone(),
            ConversationExecutionContext {
                session_binding: Some(SessionBinding {
                    provider: Some("literouter".into()),
                    profile_id: None,
                    model: Some("model-chat-a".into()),
                    permission_mode: None,
                    ..Default::default()
                }),
                ..Default::default()
            },
            CancellationToken::new(),
            EventSink::new(tx.clone()),
        );
        let fut_b = agent.execute_in_conversation(
            "task-b".into(),
            "hello b".into(),
            workspace.clone(),
            ConversationExecutionContext {
                session_binding: Some(SessionBinding {
                    provider: Some("openai_compatible".into()),
                    profile_id: None,
                    model: Some("model-chat-b".into()),
                    permission_mode: None,
                    ..Default::default()
                }),
                ..Default::default()
            },
            CancellationToken::new(),
            EventSink::new(tx),
        );

        // Mutate global SelectedModel while both runs are in flight; neither run may observe it.
        selected_model.set("global-mutated");

        let (res_a, res_b) = tokio::join!(fut_a, fut_b);
        assert_eq!(res_a.expect("chat A succeeds"), "done");
        assert_eq!(res_b.expect("chat B succeeds"), "done");
        assert_eq!(
            seen_default.lock().expect("lock").as_slice(),
            &[Some("model-chat-a".to_string())]
        );
        assert_eq!(
            seen_alt.lock().expect("lock").as_slice(),
            &[Some("model-chat-b".to_string())]
        );
        let _ = std::fs::remove_dir_all(workspace);
    }

    /// The shell's chat model selection is a chat-scoped preference. A Hive
    /// task resolves its model from the isolated `hive` route and the durable
    /// `hive_model` setting, so the global selection must never reach the
    /// provider dispatch for a Hive task.
    #[tokio::test]
    async fn hive_task_ignores_global_selected_model() {
        use crate::{ConversationExecutionContext, SelectedModel};
        use evohime_model_gateway::{
            providers::{ChatFuture, ChatMessage, ModelProvider, ProviderKind, TokenStream},
            tools::{ChatResult, ToolSpec},
        };

        struct ModelRecorder {
            default_model: String,
            seen: Arc<std::sync::Mutex<Vec<Option<String>>>>,
        }

        impl ModelProvider for ModelRecorder {
            fn kind(&self) -> ProviderKind {
                ProviderKind::Mock
            }

            fn model_name(&self) -> &str {
                &self.default_model
            }

            fn base_url(&self) -> &str {
                "https://example.invalid/v1"
            }

            fn stream_chat(&self, _messages: &[ChatMessage]) -> TokenStream {
                Box::pin(futures_util::stream::empty())
            }

            fn chat_with_tools(
                &self,
                model: Option<&str>,
                _messages: &[ChatMessage],
                _tools: &[ToolSpec],
            ) -> ChatFuture {
                let seen = self.seen.clone();
                let recorded = model.map(str::to_owned);
                Box::pin(async move {
                    seen.lock().expect("lock").push(recorded);
                    Ok(ChatResult {
                        content: "done".into(),
                        thinking: None,
                        tool_calls: Vec::new(),
                        usage: None,
                    })
                })
            }
        }

        let seen_hive = Arc::new(std::sync::Mutex::new(Vec::new()));
        let seen_chat = Arc::new(std::sync::Mutex::new(Vec::new()));
        let mut routes: std::collections::HashMap<String, Arc<dyn ModelProvider>> =
            std::collections::HashMap::new();
        routes.insert(
            "hive".into(),
            Arc::new(ModelRecorder {
                default_model: "hive-route-model".into(),
                seen: seen_hive.clone(),
            }),
        );
        routes.insert(
            "default".into(),
            Arc::new(ModelRecorder {
                default_model: "chat-route-model".into(),
                seen: seen_chat.clone(),
            }),
        );
        let gateway = Arc::new(ModelGateway::from_routes("default", routes).expect("gateway"));
        let selected_model = SelectedModel::default();
        selected_model.set("chat-user-model");
        let agent = ToolAgent::new(gateway, Arc::new(ToolRegistry::bootstrap()))
            .with_selected_model(selected_model.clone());
        let workspace = std::env::temp_dir().join(format!(
            "evohime-hive-ignores-global-model-{}",
            uuid::Uuid::new_v4()
        ));
        std::fs::create_dir_all(&workspace).expect("create workspace");
        let (tx, _rx) = tokio::sync::mpsc::channel(32);

        let fut_hive = agent.execute_in_conversation(
            "task-hive-model".into(),
            "hello hive".into(),
            workspace.clone(),
            ConversationExecutionContext {
                dispatch_traffic_scope:
                    evohime_local_storage::domains::receipts::DispatchTrafficScope::Hive,
                preferred_route_hint: Some("hive".into()),
                ..Default::default()
            },
            CancellationToken::new(),
            EventSink::new(tx.clone()),
        );
        let fut_chat = agent.execute_in_conversation(
            "task-chat-model".into(),
            "hello chat".into(),
            workspace.clone(),
            ConversationExecutionContext::default(),
            CancellationToken::new(),
            EventSink::new(tx.clone()),
        );
        let (res_hive, res_chat) = tokio::join!(fut_hive, fut_chat);
        let hive_result = res_hive.expect("hive task succeeds");
        assert!(hive_result.starts_with("done"));
        assert!(hive_result.contains("Метрики Core"));
        assert_eq!(res_chat.expect("chat task succeeds"), "done");
        // The Hive dispatch must not carry the chat selection: `None` means
        // the provider keeps its own isolated route model. The chat dispatch
        // keeps the user's model.
        assert_eq!(seen_hive.lock().expect("lock").as_slice(), &[None]);
        assert_eq!(
            seen_chat.lock().expect("lock").as_slice(),
            &[Some("chat-user-model".to_string())]
        );
        let _ = std::fs::remove_dir_all(workspace);
    }

    #[tokio::test]
    async fn session_binding_isolates_parallel_permission_modes() {
        use crate::{ConversationExecutionContext, SessionBinding};
        use evohime_model_gateway::{
            providers::{
                ChatFuture, ChatMessage, ChatRole, ModelProvider, ProviderKind, TokenStream,
            },
            tools::{ChatResult, ToolSpec},
        };
        use evohime_permissions::{
            Permission, PermissionDecision, PermissionEngine, PermissionMode,
        };

        struct WriteOnceProvider;

        impl ModelProvider for WriteOnceProvider {
            fn kind(&self) -> ProviderKind {
                ProviderKind::LiteRouter
            }

            fn model_name(&self) -> &str {
                "mock-model"
            }

            fn base_url(&self) -> &str {
                "https://example.invalid/v1"
            }

            fn stream_chat(&self, _messages: &[ChatMessage]) -> TokenStream {
                Box::pin(futures_util::stream::empty())
            }

            fn chat_with_tools(
                &self,
                _model: Option<&str>,
                messages: &[ChatMessage],
                _tools: &[ToolSpec],
            ) -> ChatFuture {
                let already_called_tool = messages
                    .iter()
                    .any(|message| message.role == ChatRole::Tool);
                let target = if messages.iter().any(|message| {
                    message.role == ChatRole::User && message.content.contains("a.txt")
                }) {
                    "a.txt"
                } else {
                    "b.txt"
                };
                Box::pin(async move {
                    if !already_called_tool {
                        Ok(ChatResult {
                            content: String::new(),
                            thinking: None,
                            tool_calls: vec![NativeToolCall {
                                id: format!("call-{target}"),
                                name: "write_file".into(),
                                arguments: serde_json::json!({
                                    "path": target,
                                    "content": "hello",
                                })
                                .to_string(),
                            }],
                            usage: None,
                        })
                    } else {
                        Ok(ChatResult {
                            content: "finished".into(),
                            thinking: None,
                            tool_calls: Vec::new(),
                            usage: None,
                        })
                    }
                })
            }
        }

        let permissions = PermissionEngine::new();
        // Global mode stays Ask: neither Allow nor Deny is leaked globally.
        permissions.set_all_modes(PermissionMode::Ask).await;
        let tools = Arc::new(ToolRegistry::bootstrap_with_permissions(
            permissions.clone(),
        ));
        let gateway = Arc::new(ModelGateway::from_provider(Arc::new(WriteOnceProvider)));
        let agent = ToolAgent::new(gateway, tools);
        let workspace = std::env::temp_dir().join(format!(
            "evohime-session-isolation-perms-{}",
            uuid::Uuid::new_v4()
        ));
        std::fs::create_dir_all(&workspace).expect("create workspace");
        let (tx, mut rx) = tokio::sync::mpsc::channel(64);

        let fut_readonly = agent.execute_in_conversation(
            "task-readonly".into(),
            "write a.txt".into(),
            workspace.clone(),
            ConversationExecutionContext {
                session_binding: Some(SessionBinding {
                    permission_mode: Some(PermissionMode::Deny),
                    ..Default::default()
                }),
                ..Default::default()
            },
            CancellationToken::new(),
            EventSink::new(tx.clone()),
        );
        let fut_full = agent.execute_in_conversation(
            "task-full".into(),
            "write b.txt".into(),
            workspace.clone(),
            ConversationExecutionContext {
                session_binding: Some(SessionBinding {
                    permission_mode: Some(PermissionMode::Allow),
                    ..Default::default()
                }),
                ..Default::default()
            },
            CancellationToken::new(),
            EventSink::new(tx.clone()),
        );

        let (res_ro, res_full) = tokio::join!(fut_readonly, fut_full);
        assert!(res_ro.is_ok());
        assert!(res_full.is_ok());

        // Global permission mode must remain Ask after both runs finish.
        assert_eq!(
            permissions.mode(Permission::FilesystemWrite).await,
            PermissionMode::Ask
        );
        assert_eq!(
            permissions.check(Permission::FilesystemWrite).await,
            PermissionDecision::NeedsApproval
        );

        // Drain events and ensure read_only did not trigger an approval request.
        drop(tx);
        while let Some(event) = rx.recv().await {
            if let CoreEvent::ApprovalRequired { task_id, .. } = event {
                panic!("unexpected approval prompt for {task_id}");
            }
        }
        let _ = std::fs::remove_dir_all(workspace);
    }

    #[tokio::test]
    async fn session_binding_rejects_unconfigured_provider_before_creating_agent_run() {
        use crate::SessionBinding;

        let dir = std::env::temp_dir().join(format!(
            "evohime-session-unconfigured-provider-{}",
            uuid::Uuid::new_v4()
        ));
        std::fs::create_dir_all(&dir).expect("create dir");
        let journal = EventJournal::open(dir.join("journal.db")).expect("journal opens");
        let gateway = Arc::new(evohime_model_gateway::mock_gateway(vec!["ok".into()]));
        let agent = Arc::new(ToolAgent::new(gateway, Arc::new(ToolRegistry::bootstrap())));
        let (coordinator, mut events) =
            TaskCoordinator::new_with_journal(32, Some(agent), journal.clone());

        coordinator
            .dispatch(CoreCommand::StartTask {
                task_id: "task-bad-provider".into(),
                prompt: "hello".into(),
                workspace_root: Some(dir.clone()),
                hive_project_root: None,
                hive_project_id: None,
                preferred_route_hint: None,
                conversation: None,
                goal_id: None,
                session_binding: Some(SessionBinding {
                    provider: Some("nonexistent_provider".into()),
                    profile_id: None,
                    model: None,
                    permission_mode: None,
                    ..Default::default()
                }),
            })
            .await
            .expect("dispatch returns");

        let (task_id, error) = loop {
            let event = tokio::time::timeout(std::time::Duration::from_secs(2), events.recv())
                .await
                .expect("receives failure event")
                .expect("event channel open");
            match event {
                CoreEvent::TaskFailed { task_id, error } => break (task_id, error),
                CoreEvent::AssistantDelta { .. } => continue,
                other => panic!("expected TaskFailed, got {other:?}"),
            }
        };
        assert_eq!(task_id, "task-bad-provider");
        assert!(error.contains("provider_not_configured"), "{error}");

        let database = journal.database().lock().await;
        let run_count: i64 = database
            .connection()
            .query_row(
                "SELECT COUNT(*) FROM agent_run_effects WHERE task_id = 'task-bad-provider'",
                [],
                |row| row.get(0),
            )
            .expect("query agent_runs");
        assert_eq!(run_count, 0);
        drop(database);
        let _ = std::fs::remove_dir_all(dir);
    }
}
