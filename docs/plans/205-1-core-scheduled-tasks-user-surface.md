# План 205.1 — Core: авто-definition, удаление расписания, события жизненного цикла запуска

## Scope

Контракт и storage-слой в `crates/evohime-core` и `crates/evohime-local-storage`:

- **Авто-definition для preset-расписаний.** `dispatch_save_automation_schedule`
  (`crates/evohime-core/src/ipc_bridge_automation.rs`): при непустом `preset_id`
  и отсутствии definition (`unknown_definition`) Core создаёт definition
  автоматически — детерминированный `definition_id = auto:<hex(sha256(owner_scope|preset_id|revision))[..16]>`,
  `definition_json = {"kind":"invocation_preset","preset_id":…,"revision":…,"content_hash":…}`,
  `definition_hash` — SHA-256 от `definition_json`. Явно переданный `definition_id`,
  который не существует и не совпадает с детерминированным, по-прежнему отклоняется
  (`unknown_definition`) — ручной обход контракта невозможен.
- **Удаление расписания.** `automation_store::delete_schedule(connection, schedule_id, now_ms)`
  — удаляет запись schedule (runs и их events сохраняются: история не
  каскадируется). Новая proto-команда `automation.deleteSchedule`
  (`crates/desktop-ipc/proto/evohime.desktop.proto`), диспетчер
  `dispatch_delete_automation_schedule`, ответ `automation.schedule_deleted`.
  Idempotent: удаление несуществующего id возвращает `deleted: true`.
- **События жизненного цикла запуска.** Journal-события (append через
  `journal.append_event` с source = `schedule_id`, как уже сделано для
  `automation.preset_blocked` / `automation.schedule_missed`):
  - `automation.run_started` — payload: `schedule_id`, `run_id` (для preset-пути —
    workflow `run_id` вида `preset-<hex>`), `preset_id`, `preset_revision`,
    `definition_id`, `slot`, `workspace_path`;
  - `automation.run_finished` — payload: те же идентификаторы + `outcome`
    (`succeeded` | `failed` | `cancelled` | `blocked`) и `error_code` при неудаче.
  Для preset-пути `run_finished` публикуется по завершении/отмене workflow-прогона
  в `spawn_workflow_drive`/runtime-терминации; для definition-only пути — по
  transition_run в терминальное состояние.

## Зависимости

- **Blocking:** [План 205.0](./205-0-core-scheduled-tasks-user-surface.md).
- **Optional:** [План 203](./203-0-core-service-migration-and-cleanup.md) — при
  переносе `ipc_bridge_automation` в сервис-модуль этап ребейзится.

## Изменяемые контракты

- `crates/desktop-ipc/proto/evohime.desktop.proto` — новая команда
  `DeleteAutomationSchedule` (обе стороны, `check:protocol`).
- `crates/evohime-local-storage/src/automation_store.rs` — `delete_schedule`.
- `crates/evohime-core/src/ipc_bridge_automation.rs` — авто-definition,
  диспетчер удаления, публикация `run_started`/`run_finished`.
- `crates/evohime-core/src/ipc_bridge_ambient_automation_collaboration.rs` —
  маршрутизация новой команды.
- `desktop/evohime-electron/src/main/shell-bridge.ts`, `src/shared/api.ts` —
  проксирование `automation.deleteSchedule` (allow-list, bounded-валидация).

## Recovery и безопасность

- Авто-definition создаётся в той же транзакции/замке БД, что и расписание:
  сбой между шагами не оставляет schedule без definition (definition
  идемпотентно пересоздаётся при повторном `saveSchedule`).
- Удаление не трогает `automation_runs`/`automation_run_events` и архивы —
  история прошлых запусков остаётся читаемой после удаления расписания.
- Payloads событий не содержат значений inputs пресета и credentials — только
  идентификаторы и хэши.
- Bounded id (`MAX_ID_BYTES`), валидация hour/minute/timezone/grace сохраняются.

## Verification

- Unit-тесты `automation_store` (`delete_schedule`, идемпотентность, сохранение runs).
- Тесты `ipc_bridge_automation`: авто-definition создаётся и переиспользуется;
  `saveSchedule` с неизвестным сторонним definition_id отклоняется; события
  `run_started`/`run_finished` публикуются с корректными payload для preset- и
  definition-only путей; `deleteSchedule` идемпотентен.
- `cargo test -p evohime-local-storage` и узкие фильтры `cargo test -p evohime-core automation`.
- `npm run check:protocol` в `desktop/evohime-electron`; IPC regression tests
  (known-answer vector не меняется).

## Release evidence

- Зелёные `core.yml` jobs (`cargo test -p evohime-local-storage`, `-p evohime-core`,
  Rust documentation gates) и Electron `check:protocol`/`typecheck` в CI.

## Rollback

- Откат коммита этапа: новая proto-команда удаляется с обеих сторон одновременно;
  авто-definition отключается возвратом прежней ветки `unknown_definition`.
  Схема SQLite не меняется — миграции не требуются.
