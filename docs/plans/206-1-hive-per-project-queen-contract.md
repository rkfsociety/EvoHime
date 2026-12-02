# План 206.1 — Контракт: project scope в настройках Улья

## Scope

`crates/evohime-hive-contract` и соседние контракты:

- **Проектная идентичность.** `HiveSettings` получает явную модель проекта:
  стабильный `project_id` (генерируется при регистрации, идентичность мира;
  перенос каталога не меняет id), канонический абсолютный путь checkout,
  отображаемое имя, флаги автономности Pulse и Self-Tools.
  `watched_repositories` мигрирует в эту модель без потери данных: старое
  поле читается при загрузке настроек (persist через `SetHiveSettingCommand` /
  `ipc_bridge_hive_state.rs` в durable storage Core) и переводится в записи
  проектов; схема БД в этом этапе не меняется (перенос ключа Survey на
  `project_id` — отдельная миграция в 206.3), миграция настроек —
  нормализация структуры настроек.
- **IPC-контракт проектов и lazy-detail.** Для lifecycle-операций
  (добавление/удаление проекта с drain задач, обновление проекта и допусков) и
  lazy-detail подгрузки агентов/чата выбранного проекта (206.2, 206.4) в
  `evohime.desktop.proto` и `SetHiveSettingCommand` фиксируется совместимое
  дополнение (minor-версия протокола).
- **Upgrade-миграция с сохранением поведения.** Перед миграцией настройки
  бэкапятся (копия старого формата рядом с durable-записью). Миграция
  идемпотентна (повторный запуск не дублирует проекты — дедупликация по
  каноническому пути) и обязана воспроизводить сегодняшнее поведение:
  - `eva_workspace_path` при включённом Pulse (`proactive_evolution_enabled`)
    регистрируется как проект с `allow_self_tools=true` и
    `allow_autonomous_pulse=true`;
  - если Pulse для self-development не был включён — проект регистрируется с
    `allow_self_tools=true`, `allow_autonomous_pulse=false`;
  - проекты из `watched_repositories` — с прежними `project_permissions`
    (отсутствие записи = безопасный дефолт «только чтение») и
    `allow_autonomous_pulse=false`.
  Обязателен тест «старые настройки → старые возможности» на реальном формате
  файла настроек: мигрировавший self-development checkout сохраняет Survey и
  автономные задачи, прочие проекты — нет.
- **Schema version и forward-compat.** `HIVE_SETTINGS_SCHEMA_VERSION`
  повышается (2 → 3). Текущий `#[serde(deny_unknown_fields)]` на
  `HiveSettings` снимается и заменяется сохранением неизвестных полей
  (`#[serde(flatten)]`), чтобы клиент со старой схемой, прочитав новые
  настройки, не падал и не терял неизвестные поля при перезаписи. Тестовая
  матрица Electron ↔ Core: новый Core + старые настройки, новый Core + новые
  настройки перечитаны новым Core.
- **Удаление «основного» проекта — staged.** `primary_workspace_path()`
  помечается `#[deprecated]` и сохраняется как shim над списком проектов
  (первый проект с прежней fallback-семантикой только для переходного периода).
  Помимо `core_coordinator_routing.rs` (переводится в 206.2), остальные
  вызыватели — в `evohime-hive` (`pulse.rs` и тест в `settings.rs`, scope
  206.3), поэтому **фактическое удаление shim'а — в конце 206.3**, после
  перевода `pulse.rs` на `HiveSettings::projects()`; 206.2 только добавляет
  `#[deprecated]` и переводит вызывателей Core, не удаляя shim (иначе
  сборка `evohime-hive` между 206.2 и 206.3 ломается). Fallback на
  `eva_workspace_path` исчезает: self-development checkout либо зарегистрирован
  как проект, либо его нет; сама настройка удаляется полностью — legacy-ключ
  читается из unknown_fields, регистрируется как проект и после миграции из
  файла настроек пропадает.
  В proto типизированного поля primary-пути нет (настройки передаются
  generic-значением `SetHiveSettingCommand`), поэтому изменение настроек
  остаётся совместимым дополнением с minor-версией протокола; генерируемые
  типы обновляются, клиенты старой версии читают старое подмножество полей.
- **Флаги Self-Tools в допусках проекта.** `HiveProjectPermissions`
  дополняется полями `allow_self_tools` (включает каталог `eva_workspace_*`
  в этом проекте; существующие `read`, `edit`, `run_commands`, `commit`,
  `push` продолжают действовать внутри checkout и флагом не
  переопределяются) и `allow_autonomous_pulse` (участие в цикле Pulse). Дефолты — выключены
  (безопасный старт, как `proactive_evolution_enabled`). Исключение —
  миграция выше. Выключенный Pulse запрещает только автономные задачи;
  ручной Survey/задачи через UI разрешены.
- **`is_primary` per project.** `is_primary` в `hive_cities` переосмысляется
  как «главный город мира-проекта» (один на проект, а не один глобально):
  при миграции каждый существующий город привязывается к миру своего
  workspace-пути, его `is_primary` сохраняется. Проект без города получает
  город при первой Survey. UX сцены (камера/фокус/уведомления при многих
  мирах) — в 206.4.
- **Валидация.** Лимит 256 проектов сохраняется как hard-limit валидации
  (обоснование масштаба — бюджет тика, см. 206.0/206.3); пути канонизируются
  существующим `validate_project_directory` + `paths_refer_to_same_repo`;
  дубликаты (тот же checkout под другим путём) отклоняются — и в API
  добавления, и в дедупликации миграции legacy-ключа `eva_workspace_path`
  (по каноническому пути).

## Зависимости

- **Blocking:** [План 206.0](./206-0-hive-per-project-queen.md).
- **Optional:** нет.

## Изменяемые контракты

- `crates/evohime-hive-contract/src/settings.rs` — модель проектов
  (project_id, канонический путь), флаги допусков, schema version,
  `#[deprecated] primary_workspace_path` shim;
- `crates/evohime-hive-contract/src/state.rs` — project scope в
  `HiveStateSnapshot` (заполняется в 206.2);
- `crates/desktop-ipc/proto/evohime.desktop.proto` — поля настроек Улья
  (совместимое дополнение, minor-версия протокола);
- тесты контракта `evohime-hive-contract` — миграция (включая
  «старые настройки → старые возможности» и идемпотентность), дефолты,
  лимиты, forward-compat чтения.

## Документация

Минимальное инкрементальное обновление в этом этапе (полное описание —
в 206.4): пометка в `docs/architecture/hive.md`, что `primary_workspace_path`
deprecated и миграция настроек происходит, чтобы документация не врала между
этапами.

## Готовность

- `cargo test -p evohime-hive-contract` зелёный в CI (локально по правилу 4
  AGENTS.md выполняются только `git diff --check` и текстовые проверки);
- миграция старых `watched_repositories` и `eva_workspace_path` покрыта
  тестом на реальном формате файла настроек, включая сохранение
  работоспособности self-development после апгрейда;
- `npm run check:protocol` в `desktop/evohime-electron` зелёный.
