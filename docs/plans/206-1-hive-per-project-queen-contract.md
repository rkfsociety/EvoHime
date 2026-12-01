# План 206.1 — Контракт: project scope в настройках Улья

## Scope

`crates/evohime-hive-contract` и соседние контракты:

- **Проектная идентичность.** `HiveSettings` получает явную модель проекта:
  канонический абсолютный путь checkout (ключ уже используется в
  `project_permissions`), отображаемое имя, включённость автономности Pulse и
  включённые Self-Tools. `watched_repositories` мигрирует в эту модель без
  потери данных: старое поле читается при загрузке настроек (persist через
  `core.setHiveSetting` в durable storage Core) и переводится в записи
  проектов; схема БД не меняется, миграция — нормализация структуры настроек.
- **Удаление «основного» проекта.** `primary_workspace_path()` удаляется из
  публичного контракта; вместо него — `HiveSettings::projects()`,
  возвращающий все зарегистрированные проекты в детерминированном порядке.
  Fallback на `eva_workspace_path` исчезает: self-development checkout либо
  зарегистрирован как проект, либо его нет.
- **Флаги Self-Tools в допусках проекта.** `HiveProjectPermissions`
  дополняется полями `allow_self_tools` (чтение/правка/команды/commit/push
  уже покрыты существующими полями; флаг включает каталог `eva_workspace_*` в
  этом проекте) и `allow_autonomous_pulse` (участие в цикле Pulse). Дефолты —
  выключены (безопасный старт, как `proactive_evolution_enabled`).
- **Валидация.** Лимит 256 проектов сохраняется; пути канонизируются
  существующим `validate_project_directory` + `paths_refer_to_same_repo`;
  дубликаты (тот же checkout под другим путём) отклоняются.

## Зависимости

- **Blocking:** [План 206.0](./206-0-hive-per-project-queen.md).
- **Optional:** нет.

## Изменяемые контракты

- `crates/evohime-hive-contract/src/settings.rs` — модель проектов, флаги
  допусков, удаление `primary_workspace_path`;
- `crates/evohime-hive-contract/src/state.rs` — project scope в
  `HiveStateSnapshot` (заполняется в 206.2);
- `crates/desktop-ipc/proto/evohime.desktop.proto` — поля настроек Улья
  (совместимое дополнение, minor-версия протокола);
- тесты контракта `evohime-hive-contract` — миграция настроек, дефолты,
  лимиты.

## Готовность

- `cargo test -p evohime-hive-contract` зелёный;
- миграция старых `watched_repositories` покрыта тестом на реальном
  формате файла настроек;
- `npm run check:protocol` в `desktop/evohime-electron` зелёный.
