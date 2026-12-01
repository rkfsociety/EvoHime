# План 203.3 — Волна 3: Тяжёлые подсистемы (`rag-memory`, `remote-a2a`, `workflow-engine`)

## Цель этапа
Вынести из `evohime-core` три самые объёмные прикладные подсистемы (>1.2 МБ суммарного исходного кода и десятки тест-кейсов).

## Состав переноса и удаления из `evohime-core`
1. **`rag-memory` → `crates/evohime-rag-memory` (`evohime-rag-memory.exe`):**
   - Перенос `workspace_rag.rs`, `workspace_rag_evidence.rs`, `workspace_rag_index.rs`, `workspace_rag_retrieval.rs`, `workspace_rag_tests.rs`, `knowledge_source_registry_project_role.rs`, `project_knowledge_notebook.rs`, `memory_extraction.rs` (74.7 KB), `memory_extraction_tests.rs`, `offline_experience_consolidation.rs`, `experience_replay_library.rs`, `memory_retrieval.rs`.
   - Переключение `core_agent_memory.rs` и `ipc_bridge_ambient_workspace_memory.rs` на `ModuleRegistry` (`rag.search`, `memory.extract` и др.); чтение/запись в SQLite выполняется через чёткий persistence-порт ядра.
2. **`remote-a2a` → `crates/evohime-remote` (`evohime-remote.exe`):**
   - Перенос `external_agent_a2a.rs`, `external_agent_a2a_runtime.rs`, `external_coding_agent_adapter.rs`, `remote_conversation_channels.rs`, `remote_client_control_plane.rs`, `durable_remote_task_bridge.rs`.
   - Переключение `ipc_bridge_advanced_extensions.rs`, `ipc_bridge_workspace_commands_extensions.rs` и `core_coordinator_orchestration_runtime.rs` на `ModuleRegistry`.
3. **`workflow-engine` → `crates/evohime-workflow` (`evohime-workflow.exe`):**
   - Перенос логики и тестов из `workflow.rs` (76.8 KB), `workflow_runtime.rs` (75.6 KB), `workflow_runtime_tests.rs`, `workflow_execution.rs`, `workflow_runner.rs`, `workflow_registry.rs`, `workflow_adapters.rs`, `workflow_package.rs`, `workflow_templates.rs`, `workflow_optimization_lab.rs`, `child_workflow.rs`, `conversational_workflow_composer.rs`, `visual_workflow_builder.rs`, `domain_workflow_recipes.rs`, `automation.rs`, `automation_runtime.rs`, `automation_scheduler.rs`, `automation_simulation.rs`, `automation_acceptance.rs`, `event_trigger_runtime.rs`, `durable_background_execution.rs`, `durable_background_execution_runtime.rs`, `dependency_aware_task_graph.rs`, а также разгрузка `core_coordinator_workflow*.rs`.
   - Оставление в `evohime-core` только тонкого IPC-адаптера для UI и permission checks, делегирующего выполнение в `evohime-workflow.exe`.

## Проверка этапа
- Зелёные CI-пайплайны `rag-memory.yml`, `remote-a2a.yml`, `workflow-engine.yml`, `core.yml`.
- Контрактные тесты ядра на деградацию при временной остановке `workflow-engine` / `rag-memory` (базовый чат и локальные инструменты продолжают работать).

## Статус реализации (2026-11-30)
- `remote-a2a` — файлы runtime/адаптера и каналов уже удалены из `evohime-core`; дальнейшая работа по этому пункту не требуется.
- `rag-memory` — `memory_extraction`, `memory_retrieval`, `project_knowledge_notebook` и связанные контракты перенесены; `workspace_rag*` всё ещё исполняются в ядре через Core-owned SQLite/persistence facade.
- `workflow-engine` — ранее перенесены отдельные контракты и детерминированная симуляция, но запуск workflow и расписаний остаётся in-process в Core.
- Текущий шаг: `automation_scheduler` перенесён в сервис `workflow-engine`; capability `workflow.schedule_decide` вычисляет решение расписания без доступа к БД, а Core сохраняет SQLite/CAS cursor и создаёт обычный запуск. Это первый рабочий срез делегирования планировщика, не перенос workflow runtime.
- Шаг 2 (2026-12-01): в сервис `evohime-workflow` перенесены и из `evohime-core` физически удалены 12 самодостаточных модулей workflow-домена (~290 КБ исходников с тестами): `workflow.rs` (`workflow/v1` contract), `workflow_registry.rs`, `workflow_runner.rs`, `workflow_templates.rs`, `workflow_execution.rs`, `automation.rs`, `automation_acceptance.rs`, `automation_runtime.rs`, `conversational_workflow_composer.rs`, `visual_workflow_builder.rs`, `event_trigger_runtime.rs`, `durable_background_execution.rs`. Все 87 перенесённых тестов проходят в крейте-сервисе (`cargo test -p evohime-workflow --lib`, локально 2026-12-01). В `evohime-core` модули заменены переходными glob-реэкспортами из `evohime-workflow` (переходная lib-зависимость ядра — по образцу `evohime-remote`), все ссылки ядра и `evohime-eval` продолжают резолвиться. `workflow_optimization_lab.rs` остался в ядре (зависимость от `agent_benchmark_matrix`); `workflow_runtime.rs`, `workflow_adapters.rs`, `child_workflow.rs` остаются до отдельных срезов (связь с tool runtime / SQLite / child contracts).
- Шаг 4 (2026-12-01): `workspace_rag` полностью перенесён в `evohime-rag-memory` (модуль + подсистемы `index`, `retrieval`, `evidence` и 74 теста, ~180 КБ); в ядре остался переходный glob-реэкспорт, SQLite по-прежнему открывает и передаёт ядро. 74 теста крейта-сервиса зелёные (`cargo test -p evohime-rag-memory --lib`, локально 2026-12-01); схема `workspace-query-plan.schema.json` переехала вместе с модулем. Пункт `rag-memory` этапа 3 закрыт; остаётся перенос `workflow` runtime-части (`workflow_runtime`, `workflow_adapters`, `child_workflow`, `durable_background_execution_runtime`) и `hive_delegation`.
- Шаг 3 (2026-12-01): чистая логика workflow-пакетов (`workflow_package.rs`, ~24 КБ с тестами) перенесена в `evohime-workflow`; в ядре остался тонкий SQLite-фасад с двумя persistence-функциями (`persist_rebind`, `commit_import`) поверх контрактов `evohime-local-storage`. 91 тест крейта-сервиса зелёный (`cargo test -p evohime-workflow --lib`, локально 2026-12-01).
