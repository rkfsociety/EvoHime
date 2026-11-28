# План 205.2 — Runtime-интеграция и recovery: полная история исходов, capacity, пропущенные слоты

## Scope

Доведение исполнительного контура до состояния, в котором история запусков
полна и не зависит от способа завершения процесса:

- **Исход preset-прогона фиксируется всегда.** Сегодня при ошибке
  `start_invocation_preset` публикуется `automation.preset_blocked`, но
  успешные/неуспешные завершения workflow-прогона не привязаны к `schedule_id`.
  Этап добавляет публикацию `automation.run_finished` (Этап 1) на терминации
  workflow-прогона, запущенного планировщиком, включая отмену и аварийное
  завершение runtime (`failed`, `cancelled`).
- **Capacity не теряет слот молча.** Если `spawn_workflow_drive` возвращает
  `false` (background task capacity exhausted), это фиксируется как
  `automation.run_finished { outcome: "blocked", error_code: "capacity_exhausted" }`;
  слот уже продвинут CAS-курсором — повторного автозапуска нет, но исход виден
  в истории и чате. Документируется: пропуск из-за capacity не ретраится
  автоматически (инвариант «курсор продвинут → слот не переигрывается»).
- **Recovery после перезапуска Core.** Poll-цикл опирается на durable курсор:
  после рестарта незавершённые workflow-прогоны планировщика переоткрываются
  существующим recovery workflow runtime; если прогон не восстанавливается,
  публикуется `automation.run_finished { outcome: "failed", error_code: "run_lost_after_restart" }`
  — история не остаётся с «висящим» запуском. Проверяется отсутствие дублей по
  idempotency_key (`find_run_by_idempotency` / dedup `preset-<hash>` run_id).
- **Пропущенные слоты.** Классификация `Missed` (после grace) уже публикует
  `automation.schedule_missed` — подтверждается тестом, что событие видно в
  истории расписания и не смешивается с успешными запусками.

## Зависимости

- **Blocking:** [План 205.1](./205-1-core-scheduled-tasks-user-surface.md).
- **Optional:** [План 194](./194-0-core-background-jobs-control-center.md) —
  projection detached runs остаётся независимой; настоящий этап не создаёт
  второй механизм восстановления.

## Изменяемые контракты

- `crates/evohime-core/src/ipc_bridge_automation.rs` — публикация терминальных
  событий планировщика, обработка capacity.
- `crates/evohime-core/src/ipc_bridge_advanced_provider.rs` — путь ручного
  `start_invocation_preset` не публикует scheduled-события (только
  schedule-triggered запуски помечаются `trigger: "timer"`).
- Интеграционные тесты poll-цикла в существующих тестовых модулях bridge.

## Recovery и безопасность

- CAS-курсор (`advance_schedule_slot`) не изменяется: второй generation Core не
  может переиграть тот же слот.
- `run_lost_after_restart` — честный typed исход, не подмена успешным статусом
  (соответствует правилу проекта о `unavailable`/typed ошибках).
- События остаются bounded (ограниченный payload, без inputs/секретов).

## Verification

- Тест: workflow-прогон планировщика завершается успешно → в журнале есть
  `run_started` и `run_finished { outcome: "succeeded" }` с одинаковым `run_id`.
- Тест: ошибка инстанцирования/дрейф пресета → `run_finished { outcome: "blocked" }`
  с `error_code` (`workflow_definition_drift`, `preset_drift_or_rebinding`, `needs_migration`).
- Тест: capacity exhausted → `blocked/capacity_exhausted`, повторный poll не
  создаёт второй запуск.
- Тест: рестарт Core между admit и терминацией → recovery закрывает прогон
  корректным исходом, дублей по idempotency_key нет.
- Тест: `Missed`-слот после grace → `automation.schedule_missed`, запуска нет.
- Узкие прогоны: `cargo test -p evohime-core automation` (без полных сборок —
  правило 4).

## Release evidence

- Зелёный `cargo test -p evohime-core` (automation-фильтры) в CI; фрагмент
  подтверждения добавляется в `docs/release-evidence.md` на Этапе 4.

## Rollback

- Откат коммита этапа возвращает поведение «только `preset_blocked`»; схема БД
  и протокол не меняются, курсоры и записи совместимы в обе стороны.
