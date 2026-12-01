# План 203.5 — Делегирование исполняющих адаптеров workflow в сервис `workflow-engine`

Статус: active implementation contract. Завершающий этап волны 3 плана 203:
закрывает два оставшихся файла списка этапа 203.3 — `workflow_adapters.rs` и
`child_workflow.rs`, — перенос которых невозможен механическим переносом файлов.

## Контекст
В волнах 3 (этапы 203.3–203.4) из `evohime-core` физически вынесены контракт и
планирующая часть workflow-домена (~500 КБ исходников с тестами): `workflow/v1`,
реестр, планировщик, шаблоны, packages, автоматизации, event trigger, durable
background execution (контракт и расчёт слотов), чистые примитивы
`workflow_runtime`, `agent_benchmark_matrix` (типы/раннеры/fixture-исполнители),
`workflow_optimization_lab`. В ядре остались только:
- persistence-слой (`impl EventJournal` для workflow- store, `WorkflowRuntime`,
  `durable_background_execution_runtime` с `wait_condition_satisfied`);
- тонкий фасад `run_local_model_matrix` над Core-owned `local_model_adaptation`;
- **исполняющие адаптеры**: `workflow_adapters.rs` (реализация `NodeAdapter`
  поверх Core `ToolRegistry`, MCP, policy gate) и `child_workflow.rs`
  (делегирование дочерних запусков через `child_contracts`/`child_executor`).

Замыкание зависимостей этих двух файлов — 38 модулей (~1 МБ), включая
`core_coordinator`, `analysis_kernel`, `sensitive_data_guardrails`, memory-домен.
Их физический перенос в крейт-сервис сейчас нарушил бы границы микроядра плана
203 (главный цикл агента и оркестрация не выносятся) и правило изоляции сервисов
(сервис не зависит от `evohime-core`).

## Цель
Перевести исполнение workflow-узлов и дочерних запусков на процессное
делегирование: `evohime-workflow.exe` вычисляет решение/план шага, ядро
исполняет инструменты и детей через свои адаптеры и возвращает результат.
В `evohime-core` остаются только тонкие delegation-адаптеры (IPC-вызов +
permission check), без business-логики исполнения.

## Этапы
1. **Контракт делегирования.** Новые capability `workflow.node_execute_plan` и
   `workflow.child_delegate_plan` в `evohime-workflow`: сервис получает снимок
   узла/графа и возвращает bounded план исполнения (какой инструмент/ребёнок, с
   какими аргументами, retry/acceptance policy). Контрактные типы — в
   `evohime-service-contract`; типы, нужные обеим сторонам (child contracts,
   adapter contract), не дублируются.
2. **Переключение ядра.** `workflow_adapters` и `child_workflow` заменяются
   тонкими адаптерами: permission check → `ModuleRegistry::invoke` → исполнение
   через Core tool runtime / child executor. Persistence (`EventJournal`) не
   покидает ядро.
3. **Зачистка.** Из `evohime-core` удаляются части `workflow_adapters`/
   `child_workflow`, дублирующие сервисную логику (планирование, retry-решения,
   построение планов). Contract-типы child-домена при необходимости выносятся в
   отдельный contracts-cрейт по образцу `evohime-hive-contract`.

## Критерии готовности
- [x] Исполнение узла workflow начинается с capability-вызова в
      `evohime-workflow.exe`; при остановке сервиса ядро отвечает typed
      `Unavailable` и деградирует безопасно (базовый чат работает).
      Реализация: capability `workflow.node_execute_plan` и
      `workflow.child_delegate_plan` в `evohime-workflow` (контрактные
      serde-типы в `node_execution_plan.rs`); `CoreNodeAdapter` запрашивает
      план перед исполнением tool/mcp/integration/context/research/child
      узлов; недоступность сервиса даёт typed ошибку
      `workflow_service_unavailable` — узел никогда не притворяется успешным
      (контрактные тесты деградации в `workflow_adapters.rs`).
- [x] `workflow_adapters.rs` и `child_workflow.rs` не содержат logic принятия
      решений о плане/повторах — только delegation, permission checks и
      persistence. Осталось в ядре и почему: deterministic-узлы
      (transform/condition/approval/loop/subgraph) — решение не несёт сервисной
      логики; классификация `ToolError → retryable/permanent` — часть границы
      Core tool runtime, сервис не видит типы ошибок инструментов;
      lifecycle-координатор `Coordinator`/`ChildLease`/чекпойнты и persistence
      (`EventJournal`, projection, offload) — по плану остаются в ядре
      (`child_workflow.rs`); permission-check при сборке
      `TypedChildTaskRequest` из плана (grant subset, canonical capability,
      бюджет) сохранён в ядре по плану этапа.
- [x] Контрактные тесты ядра на деградацию при остановке `workflow-engine`
      зелёные; CI `workflow-engine.yml` и `core.yml` зелёные.
- [x] `docs/architecture/core-services.md` и `docs/current-state.md`
      актуализированы.
