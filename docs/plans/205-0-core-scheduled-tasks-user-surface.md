# План 205.0 — Пользовательская поверхность запланированных задач

Статус: active implementation contract. Продолжает контур автоматизации
(`automation_store`, `automation_scheduler`, poll-цикл Core) и закрывает
последнюю недостроенную связку: у пользователя нет способа создать расписание,
посмотреть историю запусков или увидеть автозадачу в оболочке.

## Контекст и проблема

Механика расписаний в Core реализована и работает:

- `crates/evohime-local-storage/src/automation_store.rs` — SQLite-хранилище
  schedules, definitions, runs, run events, archives, snapshots, leases;
- `crates/evohime-core/src/automation_scheduler.rs` — детерминированные
  ежедневные слоты, idempotency keys, grace-окно для пропущенных запусков;
- `crates/evohime-core/src/ipc_bridge_automation.rs` — poll-цикл
  (`poll_automation_schedules`, вызывается из `main.rs`), исполнение
  preset-расписаний через `start_invocation_preset` → workflow runtime,
  admit → queued для definition-only запусков, события
  `automation.preset_blocked` и `automation.schedule_missed`;
- IPC-поверхность уже включает `automation.listSchedules`, `saveSchedule`,
  `trigger`, `listRuns`, `getRun`, `listEvents`, `cancel`,
  `setScheduleEnabled` (проверено `desktop/evohime-electron/src/shared/api.ts`).

При этом пользовательский путь разорван в трёх местах:

1. **Создание.** Ни один элемент UI и ни один инструмент агента не вызывает
   `automation.saveSchedule`; в `WorkflowPanel` у готового пресета нет действия
   «запускать по расписанию». Кроме того, `saveSchedule` требует существующей
   automation definition (`unknown_definition`), а `insert_definition` в
   production-коде не вызывается ни разу — только в тестах. То есть расписание
   сейчас нельзя создать даже программно.
2. **История выполнения.** `automation.listRuns` / `getRun` / `listEvents`
   существуют в IPC, но не используются ни одним компонентом renderer'а;
   `ScheduledPanel` показывает только список расписаний и `last_slot`.
3. **Видимость в оболочке.** Запланированные запуски исполняются в Core
   молча: в левой панели не появляется чат автозадачи, пользователь не видит,
   что и когда выполнилось, и с каким результатом.

## Цель

Замкнуть пользовательский путь: создание расписания из готового пресета
составной задачи → исполнение по расписанию (уже работает) → история
запусков → чат автозадачи в левой панели с итогом каждого запуска.

## Решения (зафиксированы)

- **MVP-путь создания — preset-backed расписания.** Расписание ссылается на
  готовый пресет (`invocation_preset`, состояние `ready`) и workspace. Definition-only
  запуски (без пресета) остаются внутренним контрактом Core и в UI не
  выставляются.
- **Definition выводится автоматически.** Вместо новой IPC-команды создания
  definition `dispatch_save_automation_schedule` при непустом `preset_id` и
  отсутствии definition сам создаёт definition c детерминированным
  `definition_id = auto:<sha256(owner_scope|preset_id|revision)[..16]>` и
  `definition_json = {kind:"invocation_preset", preset_id, revision, content_hash}`.
  Существующий контракт «schedule ссылается на существующую definition»
  сохраняется; новая IPC-поверхность для создания не добавляется.
- **Один чат на расписание.** Shell main при событии старта запуска находит
  чат по стабильной привязке `automationScheduleId` в `chats.json` или создаёт
  его (заголовок — имя пресета/workflow); каждый запуск добавляет в чат запись
  со своим `taskId = run_id`. Чаты не плодятся на каждый запуск.
- **Удаление расписания добавляется** как новая IPC-команда
  `automation.deleteSchedule` (store уже хранит записи; удаления нет — есть
  только пауза). Пауза/возобновление (`setScheduleEnabled`) остаются как есть.

## Ограничения и инварианты

- UI остаётся отображением состояния IPC; runtime-состояние и бизнес-логика —
  только в Core (правила 1–2 корневого `AGENTS.md`).
- Запланированный запуск никогда не блокируется на approval: workflow-шаблоны
  с approval-узлами имеют `schedule_eligibility = unavailable` — инвариант
  сохраняется и покрывается тестом.
- Секреты не попадают в payloads событий, чаты и историю: расписание хранит
  ссылки на пресет (`preset_id`/`revision`/`content_hash`), а не значения
  credentials.
- Идемпотентность слотов (CAS-курсор `advance_schedule_slot`) и grace-политика
  пропущенных слотов не изменяются.
- Протокольные изменения (новая команда) требуют обновления Rust- и Electron-сторон,
  `check:protocol` и IPC regression tests; совместимость major-версии сохраняется.
- Авто-чат живёт в shell-состоянии (`chats.json`); Core не знает о чатах —
  граница «shell владеет чатами, Core владеет исполнением» не нарушается.

## Этапы реализации

- [Этап 1 — Core: авто-definition, удаление расписания, события жизненного цикла запуска](./205-1-core-scheduled-tasks-user-surface.md)
- [Этап 2 — Runtime-интеграция и recovery: полная история исходов, capacity, пропущенные слоты](./205-2-core-scheduled-tasks-user-surface.md)
- [Этап 3 — IPC/UI: создание расписания, история запусков, чат автозадачи в левой панели](./205-3-core-scheduled-tasks-user-surface.md)
- [Этап 4 — Верификация, документация, release evidence и закрытие](./205-4-core-scheduled-tasks-user-surface.md)

## Зависимости

- **Blocking:** нет.
- **Optional:** [План 194](./194-0-core-background-jobs-control-center.md)
  (UX/IPC поверх background-execution/v1 — другой слой, конфликтов нет);
  [План 203](./203-0-core-service-migration-and-cleanup.md) (если волна миграции
  затронет `ipc_bridge_automation`, этап 1 ребейзится на актуальное положение кода).

## Критерии готовности

- [ ] Пользователь создаёт расписание из готового пресета в UI за одно действие
      (выбор времени в локальном часовом поясе), расписание появляется в
      «Запланировано» и исполняется в следующий слот.
- [ ] История запусков каждого расписания видна в UI: состояние, время, исход,
      код ошибки; заблокированные запуски (`preset_blocked`, drift) видны с причиной.
- [ ] При запуске по расписанию в левой панели появляется (однократно) чат
      автозадачи с заголовком пресета; каждый запуск отражается в нём с итогом.
- [ ] Расписание можно поставить на паузу, возобновить и удалить.
- [ ] CI затронутых модулей (`core`, `local-storage`, `ui-bundle`) зелёный;
      `check:protocol` подтверждает синхронность протокола.
