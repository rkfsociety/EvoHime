# План 206.2 — Core: Королева с project scope и допуски per project

## Scope

`crates/evohime-core` (hive-части), `crates/evohime-hive`, `crates/tool-runtime`:

- **Scoping Королевы.** Условие королевы (`hive_world && agent_depth == 0`)
  дополняется project scope задачи: задачи одного проекта маршрутизируются
  Королеве этого проекта. Exclusion-лист инструментов Королевы, delivery gate и
  depth-правила применяются идентично для каждой Королевы; stateless-механика
  оркестрации не меняется.
- **Permission-сессии per project.** Сегодня у Улья одна фиксированная
  permission-сессия (`SESSION_ID`-константа в
  `crates/evohime-hive/src/permission_session.rs`) на весь мир. Она заменяется
  на per-project: детерминированный session id, выведенный из канонического
  пути проекта, с режимами из `HiveProjectPermissions` этого проекта; в
  worktree исходный путь проекта передаётся как сегодня, политика наследуется
  от проекта-владельца задачи. Совместимость со старым фиксированным id
  сохраняется на время миграции (одиночный проект без явных настроек = прежняя
  сессия).
- **Self-Tools по допускам.** Capability `eva_self_development` и каталог
  `eva_workspace_*` выдаются задаче любого проекта с включённым
  `allow_self_tools`; доверенные role/depth, allow-list команд (5 минут),
  тестовый gate перед commit/push и запрет на запись вне checkout сохраняются
  без изменений. Путь `eva_workspace_path` перестаёт быть единственным
  носителем Self-Tools.
- **Журнал и снимок.** События `child.workflow` и лента `hive-system-chat`
  скоупятся project scope'ом; `HiveStateSnapshot` (`ipc_bridge_hive_state.rs`)
  отдаёт список миров-проектов с королевой, активными агентами и метриками
  каждого (bounded-окно фильтруется по корню поддерева, как сегодня для
  `hive-system-chat`).
- **Изоляция миров.** Задачи разных проектов не видят отчёты, grant'ы и бюджеты
  друг друга; `DelegationGrant` остаётся в пределах мира проекта.

## Зависимости

- **Blocking:** [План 206.0](./206-0-hive-per-project-queen.md),
  [206.1](./206-1-hive-per-project-queen-contract.md).
- **Optional:** [План 203](./203-0-core-service-migration-and-cleanup.md).

## Изменяемые контракты

- `crates/evohime-core/src/core_agent_execution.rs`, `hive_delegation.rs`,
  `ipc_bridge_hive_state.rs` — project scope, permission-сессии, снимок;
- `crates/tool-runtime/src/tools/agent.rs` и реестр Self-Tools — выдача по
  допускам проекта;
- тесты `core_tests.rs`, `ipc_bridge_tests_pulse.rs` — scoping, изоляция
  миров, миграционные случаи.

## Готовность

- `cargo test -p evohime-core hive` (узкие фильтры) зелёный локально;
- полный набор и `cargo doc` gates — в CI;
- тест: два проекта с разными допусками не пересекаются по permission-сессиям
  и снапшоту.
