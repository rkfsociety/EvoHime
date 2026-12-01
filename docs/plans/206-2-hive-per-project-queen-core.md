# План 206.2 — Core: Королева с project scope и допуски per project

## Scope

`crates/evohime-core` (hive-части), `crates/evohime-hive`, `crates/tool-runtime`:

- **Scoping Королевы.** Условие королевы (`hive_world && agent_depth == 0`)
  дополняется project scope задачи (определение — в 206.0: `project_id`
  проставляется Core на границе, дочерние workflow наследуют): задачи одного
  проекта маршрутизируются Королеве этого проекта. Exclusion-лист инструментов
  Королевы, delivery gate и depth-правила применяются идентично для каждой
  Королевы; stateless-механика оркестрации не меняется.
- **Permission-сессии per project.** Сегодня у Улья одна фиксированная
  permission-сессия (`SESSION_ID`-константа в
  `crates/evohime-hive/src/permission_session.rs`) на весь мир. Она заменяется
  на per-project: session id выводится из **стабильного `project_id`**
  (введён в 206.1), а не из пути — перенос каталога проекта не инвалидирует
  permission-сессию и grant'ы; канонический путь используется только для
  валидации sandbox при выдаче допусков. Режимы — из `HiveProjectPermissions`
  этого проекта; в worktree исходный путь проекта передаётся как сегодня,
  политика наследуется от проекта-владельца задачи. Совместимость со старым
  фиксированным id — строго переходная: старый id валиден **один релизный
  цикл** (пока 206.2–206.3 не выпущены), после чего удаляется; одиночный
  проект без явных настроек тоже переходит на project_id-derived id — двух
  перманентных кодовых путей не остаётся.
- **Self-Tools по допускам.** Capability `eva_self_development` и каталог
  `eva_workspace_*` выдаются задаче любого проекта с включённым
  `allow_self_tools`. Инварианты (зафиксированы, не переопределяются per
  project): `allow_self_tools` лишь открывает каталог `eva_workspace_*`,
  внутри него продолжают действовать `allow_read/edit/commands/commit/push`
  проекта; доверенные role/depth, allow-list команд (5 минут) и тестовый gate
  перед commit/push обязательны всегда. Путь `eva_workspace_path` перестаёт
  быть единственным носителем Self-Tools.
- **Граница tool-runtime.** `tool-runtime` не знает о `HiveProjectPermissions`
  и не читает hive-настройки. Выдача остаётся caller-driven: Core сам решает
  по допускам проекта, какие `eva_workspace_*` инструменты и с каким
  разрешённым каталогом передаёт в tool-runtime; крейт получает готовый
  sandbox-путь и список инструментов, как для любого другого вызываителя.
- **Изоляция файловой системы.** Цель — изоляция проектов **друг от друга**,
  а не от операционной системы (иначе сломаются сборки и тесты — целевой
  сценарий Self-Tools). Sandbox задачи:
  - запись вне checkout проекта запрещена (как сегодня);
  - **доступ к checkout'ам других зарегистрированных проектов запрещён**
    (чтение и запись);
  - чтение системных путей и тулчейнов (`/usr/include`, `/usr/lib`,
    `%CARGO_HOME%`, `%RUSTUP_HOME%`, временные директории, конфиги
    тулчейнов и т.п.) разрешено по явному read-only allow-list, заданному
    Core; этот список — часть поставки Core, а не задача;
  - пути проверяются после канонизации: symlink/hardlink, ведущие в checkout
    другого зарегистрированного проекта, разрешаются до проверки и
    отклоняются; worktree внутри checkout проекта-владельца разрешён;
  - **sandbox задачи в worktree** = канонический путь этого worktree +
    канонический checkout проекта-владельца (иначе worktree-задачи окажутся
    «вне checkout»).
- **Журнал и снимок.** События `child.workflow` и лента `hive-system-chat`
  скоупятся project scope'ом; `HiveStateSnapshot` (`ipc_bridge_hive_state.rs`)
  отдаёт список миров-проектов с королевой, активными агентами и метриками
  каждого (bounded-окно фильтруется по корню поддерева, как сегодня для
  `hive-system-chat`). **Масштабирование снимка:** на проект отдаётся summary
  (счётчики + бюджетный индикатор), детальный список агентов/чата — по
  запросу для выбранного проекта (lazy-detail); общий размер снимка ограничен
  жёстким cap'ом (переполнение — усечение по детализации, не по проектам).
- **Изоляция миров.** Задачи разных проектов не видят отчёты, grant'ы, бюджеты
  и файлы друг друга; `DelegationGrant` остаётся в пределах мира проекта.

## Зависимости

- **Blocking:** [План 206.0](./206-0-hive-per-project-queen.md),
  [206.1](./206-1-hive-per-project-queen-contract.md).
- **Optional:** [План 203](./203-0-core-service-migration-and-cleanup.md)
  (порядок работ зафиксирован в 206.0).

## Изменяемые контракты

- `crates/evohime-core/src/core_agent_execution.rs`, `hive_delegation.rs`,
  `ipc_bridge_hive_state.rs` — project scope, permission-сессии, снимок;
- `crates/evohime-hive/src/permission_session.rs` — session id из project id;
- deprecated-`primary_workspace_path` (shim из 206.1): 206.2 только помечает
  `#[deprecated]` и переводит вызывателей Core на `projects()`; фактическое
  удаление shim'а — в конце 206.3, после перевода `pulse.rs`
  (последний вызыватель);
- выдача `eva_workspace_*` в Core (caller-driven подготовка для
  `crates/tool-runtime`) — сам `tool-runtime` изменений контракта не требует;
- тесты `core_tests.rs`, `ipc_bridge_tests_pulse.rs` — scoping, изоляция
  миров (включая symlink-доступ к чужому checkout и работу из worktree),
  миграционные случаи, сборка/тесты внутри sandbox не падают на системных
  путях.

## Готовность

- `cargo test -p evohime-core hive` (узкие фильтры) зелёный локально;
- полный набор и `cargo doc` gates — в CI;
- тест: два проекта с разными допусками не пересекаются по permission-сессиям,
  файловой изоляции и снапшоту.
