# План 203.0 — Фактический перенос вызовов из `evohime-core` в внешние сервисы и очистка микроядра

Статус: Частично: волны 1–2 и этап 203.5 закрыты, ряд подсистем вынесен. Выделить остаточную local-model adaptation, проверить отсутствие дублирования и зависимостей. Продолжение [плана 202](../architecture/core-services.md).

## Исходный контекст (исторический снимок)
В рамках Плана 202 построены контракт `evohime-service-contract`, реестр `ModuleRegistry`, пакет данных `core-assets`, 12 изолированных сервисных модулей, единый манифест `modules.manifest.json`, CI для 26 модулей и точечный рестарт в `supervisor`/`updater`.
Однако в `crates/evohime-core/src` по-прежнему остаются **317 файлов**, включая крупные прикладные подсистемы (`workflow*`, `memory_extraction.rs`, `workspace_rag*`, `ambient.rs`, `image_generation.rs`, `research*`, `evals*`, `external_agent_a2a*`, `local_model_*`, `free_provider_reliability_routing.rs`), а прямые вызовы из `core_coordinator_*` и `ipc_bridge_*` всё ещё исполняются внутри ядра. Из-за этого `evohime-core` по-прежнему собирается и тестируется ~17 минут.

## Цель
Перенести фактическую бизнес-логику и unit/integration-тесты из `crates/evohime-core/src` в изолированные сервисы, переключить все вызовы ядра на `ModuleRegistry` и физически удалить перенесённые модули и лишние зависимости из `evohime-core`, превратив `evohime-core` в тонкое микроядро.

## Границы микроядра (не выносятся)
В `crates/evohime-core` остаются только:
- главный цикл агента, сессии и оркестрация (`core_agent*`, `core_coordinator*`, `core_lifecycle`, `core_prelude`);
- IPC и транспорт (`desktop-ipc`, `pipe_server`, `unix_pipe_server`, `core_protocol`, тонкие адаптеры `ipc_bridge*`);
- SQLite и журнал событий (`evohime-local-storage`, `core_journal*`, `evohime-receipts`);
- безопасность и политики (`permissions`, `policy_gate`, `sensitive_data_guardrails`, `output_guardrail_pipeline`);
- базовый маршрутизатор и реестр (`model-gateway`, `tool-runtime`, `context-budget`, `ModuleRegistry`, `core_assets`).

## Правила переноса каждой подсистемы
1. **Сначала перенос и тесты в сервисе:** вся логика и тесты переносятся в целевой крейт (без зависимости от `evohime-core`), контрактные capability регистрируются через `evohime-service-contract`.
2. **Переключение вызовов в `core`:** прямые вызовы в `core_coordinator_*`, `core_agent_*` и `ipc_bridge_*` заменяются на `ModuleRegistry::invoke_if_ready(...)` с typed `Unavailable` fallback при недоступности сервиса.
3. **Физическое удаление из `evohime-core`:** старые `.rs` файлы, `pub mod` в `lib.rs` и тесты удаляются из `crates/evohime-core`; при необходимости контракты хранения в `evohime-local-storage` остаются без дублирования бизнес-логики.
4. **Изоляция CI:** изменения внутри конкретного сервиса обновляют только `release-versions/<module>.txt` и `release-notes/<module>.md` этого сервиса и не трогают `evohime-core` после завершения волны.

## Этапы (волны переноса)
- [Этап 1 — Неиспользуемые контракты и слабосвязанные сервисы (`computer-use`, `ambient`, `media-voice`, `research`)](./203-1-core-service-migration-and-cleanup.md)
- [Этап 2 — `evals` и доперенос в `analysis-worker`, `verifier`, `hive`](./203-2-core-service-migration-and-cleanup.md)
- [Этап 3 — Тяжёлые подсистемы (`rag-memory`, `remote-a2a`, `workflow-engine`)](./203-3-core-service-migration-and-cleanup.md)
- [Этап 4 — `model-router`, `tools-workspace`/`tools-exec`, зачистка `Cargo.toml` ядра и проверка скорости CI](./203-4-core-service-migration-and-cleanup.md)
- [Этап 5 — процессное делегирование исполняющих адаптеров workflow (`workflow_adapters`, `child_workflow`)](./203-5-core-service-migration-and-cleanup.md)

## Блокирующие зависимости
- [План 202](../architecture/core-services.md) — базовая инфраструктура микроядра и `ModuleRegistry` (готова, контракт перенесён в доменный документ).

## Актуальный остаток и критерии готовности

На 29.12.2026 `free_access_probe.rs` в Core — переходный реэкспорт из
`evohime-model-router`; не считать его неперенесённой бизнес-логикой.
Реализация `local_model_adaptation.rs`, часть runtime-исполнения workflow и
прямые библиотечные зависимости от вынесенных сервисов остаются. Сначала
сверить реальные вызовы и зависимости; безопасность, SQLite-персистентность
и эффекты, которые обязаны принадлежать Core, не выносить ради числа файлов.
Далее сохранены сведения о предыдущих волнах от 01.12.2026.
- [ ] Все перечисленные в этапах 1–4 прикладные файлы и их тесты удалены из `crates/evohime-core/src` (прогресс: перенесены и удалены из `evohime-core` 71 модуль/фрагмент — к 55 добавлены 12 файлов workflow-домена (`workflow`, `workflow_registry`, `workflow_runner`, `workflow_templates`, `workflow_execution`, `automation*`, `conversational_workflow_composer`, `visual_workflow_builder`, `event_trigger_runtime`, `durable_background_execution`), вынесенные в `evohime-workflow` с переходными реэкспортами в ядре, плюс чистая логика `workflow_package` (в ядре остался тонкий SQLite-фасад) и весь `workspace_rag*` (в ядре переходный реэкспорт, SQLite открывает ядро), чистые примитивы `workflow_runtime`, `workflow_optimization_lab` и типы/раннеры `agent_benchmark_matrix` (в ядре тонкие фасады), расчёт слотов `background_schedule_slots`; проверено чтением кода, узкими локальными тестами `cargo test -p evohime-workflow --lib` и статической сверкой ссылок 2026-12-01. Остались: `analysis_kernel*` (тонкий фасад над `evohime-local-storage` — кандидат на оставление в ядре), `hive_delegation`, `workflow*` runtime-исполнение в ядре передано этапу 203.5 (процессное делегирование `workflow_adapters`/`child_workflow`); persistence-слой `WorkflowRuntime`/`durable_background_execution_runtime` остаётся в ядре; `local_model_*` (только `run_local_model_matrix` остался в ядре как фасад над `local_model_adaptation`), `local_model_*`, `free_provider_reliability_routing*`; `free_access_probe` с тех пор перенесён, остался переходный реэкспорт).
- [ ] Все соответствующие вызовы в `core_coordinator_*`, `core_agent_*` и `ipc_bridge_*` работают через `ModuleRegistry` (прогресс: `ModuleRegistry` подключён в `IpcBridge` через `invoke_required_service`, переключены `voice_input_dictation`, `voice.command_parse`, `media.validate_image`, `media.generate_image`, `project_knowledge_notebook`, `offline_experience_consolidation`, `experience_replay_library`, `research.fetch_url`, `research.grounded_session`, `research.capture_evidence`, `research.validate_grounded`, `workflow.task_graph_*`, `workflow.batch_*`, `evals.review_plan_*`, `evals.ensemble_*`, `evals.conformance_*`, `tools.diagnostics_*`, `tools.analysis_pack_*`, `tools.architecture_*`, `tools_exec.cache_*`, `model_router.operator_*`, `model_router.guardrail_*`, `memory.consolidation_*`, `memory.replay_*`, `rag.notebook_*`, `ambient.proactivity_decide`, `verifier.plan_review_run`, `verifier.plan_revision_run` (исполнение ревью и правки планов переведено на внешний процесс `evohime-verify.exe --serve`), `workflow.node_execute_plan` и `workflow.child_delegate_plan` (этап 203.5: исполнение workflow-узлов и child-делегирование начинаются с план-вызова в `evohime-workflow.exe`, ядро исполняет план; при недоступности сервиса узел честно помечается typed unavailable). Прямая lib-зависимость ядра от `evohime-remote` устранена 2026-12-01: контрактные модули `remote_conversation_channels` и `durable_remote_task_bridge` перенесены в `evohime-service-contract` (в `evohime-remote` — реэкспорты), константы `CONTRACT_ID`/`CONTRACT_VERSION`/`A2A_PROTOCOL_VERSION`/`ACP_PROTOCOL_VERSION` подняты в контрактный крейт; обработчики `RemoteConversationChannels` и `DurableRemoteTaskBridge` в координаторе переведены на `ModuleRegistry` (`remote.channel_op`, `remote.task_bridge_op`) с честным typed Unavailable-фолбэком, SQLite-persistence осталась в ядре; `dispatch_external_coding_agent_adapter` и `dispatch_agent_client_protocol_bridge` стали тонкими форвардерами к `remote.external_agent_op`/`remote.acp_bridge_op` (двухфазный supervisor-старт `start_check`/`start_commit` и `cancel_check`/`cancel_commit` исполняет ядро, store-op персистентность исполняет ядро), реестры `external_agents`/`a2a_runtime` удалены из `IpcBridge`; `evohime-remote` остался в `evohime-core` только как dev-dependency для in-process теста жизненного цикла A2A).
- [ ] Неиспользуемые зависимости удалены из `crates/evohime-core/Cargo.toml` (прогресс: удалены `evohime-remote` из lib-зависимостей и неиспользуемая `unicode-normalization`, `Cargo.lock` обновлён офлайн-`cargo metadata` без сборки; сверка фактических `use` по `src/` и `tests/` 2026-12-01).
- [ ] Осознанно оставлено в ядре (тонкий фасад/исполнение, зафиксировано 2026-12-01): `analysis_kernel*` — runtime-исполнение сессий ядра (state machine + supervisor) и реэкспорты SQLite-типов `evohime-local-storage`; `hive_delegation` — исполнение делегированных child-агентов внутри главного цикла агента (домен «главный цикл агента и оркестрация» из границ микроядра), бизнес-логики Улья не содержит; остатки `free_provider_reliability_routing` в ядре — bounded-контрактные типы, кэши каталога провайдеров и journal-bound тесты (волна 203.4); `free_access_probe` перенесён в `evohime-model-router`; `local_model_*` и `run_local_model_matrix` — перенос в `evohime-model-router` остаётся телом волны 203.4.
- [ ] Полный прогон CI всех 26 модулей и `Rust documentation` зелёный; время сборки/тестов `core.yml` заметно сокращено и зафиксировано в `docs/release-evidence.md`.
