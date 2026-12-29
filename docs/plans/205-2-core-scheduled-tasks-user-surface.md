# План 205.2 — Runtime-интеграция и recovery: single-flight, полная история исходов, capacity, пропущенные слоты

## Scope

Доведение исполнительного контура до состояния, в котором история запусков
полна, не зависит от способа завершения процесса, и одна задача никогда не
выполняется параллельно:

- **Учёт preset-запусков в общей таблице `automation_runs`.** Сегодня
  preset-путь (`start_invocation_preset`) исполняет workflow, не создавая
  записи в `automation_runs` — по нему нельзя ни построить историю, ни
  проверить параллельность. Этап добавляет: при запуске по расписанию создаётся
  `AutomationRunRecord` (привычный жизненный цикл
  `admitted → queued → starting → running → терминальное состояние`), который
  переводится по событиям workflow-прогона; `run_id` записи совпадает с
  workflow `run_id` (`preset-<hex>`). Это не второй механизм учёта, а
  использование существующей таблицы и `transition_run`.
- **Single-flight перед каждым запуском.** Новая store-функция
  `has_active_run(connection, definition_id, owner_scope)` — существует ли
  запуск той же definition в нетерминальном состоянии (`admitted`, `queued`,
  `starting`, `running`, `waiting_approval`, `retrying`, `paused`,
  `cancelling`). Политика фиксированная (не настраиваемая матрица — минимальный
  контракт):
  - **Планировщик (слот наступил, задача уже выполняется):** запуск становится
    ожидающим — вставляется запись в состоянии `queued` с новым
    idempotency_key (очередь глубиной 1). Если ожидающий запуск уже есть,
    слот пропускается с событием
    `automation.schedule_skipped { reason: "overlap_queue_full", slot, ... }`.
  - **Продвижение очереди:** при терминации запуска (`succeeded`/`failed`/
    `cancelled`) терминационный обработчик проверяет ожидающий `queued`-запуск
    той же definition и переводит его к исполнению (`starting`); пропуск
    терминации (например, `run_lost_after_restart`) также продвигает очередь —
    очередь не зависает.
  - **Ручной триггер (`automation.trigger`, кнопка «Запустить сейчас»):** при
    активном запуске той же definition возвращается
    `{ accepted: false, error_code: "already_running" }` без постановки в
    очередь; UI показывает это сообщение пользователю.
- **Исход preset-прогона фиксируется всегда.** `automation.run_finished`
  (Этап 1) публикуется на терминации workflow-прогона, запущенного
  планировщиком, включая отмену и аварийное завершение runtime
  (`failed`, `cancelled`), и сопровождается `transition_run` записи в
  терминальное состояние.
- **Capacity не теряет слот молча.** Если `spawn_workflow_drive` возвращает
  `false` (background task capacity exhausted), это фиксируется как
  `automation.run_finished { outcome: "blocked", error_code: "capacity_exhausted" }`
  (+ `transition_run` → `failed`); ожидающий запуск очереди при этом НЕ
  продвигается принудительно до освобождения capacity — следующий poll или
  терминация разбудят его. Слот уже продвинут CAS-курсором — повторного
  автозапуска этого слота нет, исход виден в истории и чате.
- **Минимальный интервал автоматического запуска — 15 минут.** Ежедневные
  расписания удовлетворяют ограничению по построению. Точка применения при
  появлении интервальных расписаний — валидация политики при сохранении:
  интервал меньше 15 минут отклоняется `invalid_schedule_policy` (расширение
  существующей проверки `DailySchedule::new`/диспетчера). Ручной триггер
  ограничением не является.
- **Recovery после перезапуска Core.** Курсор durable, дублей по
  idempotency_key нет (`find_run_by_idempotency`, dedup `preset-<hash>`).
  Запуски, оставшиеся в нетерминальном состоянии от предыдущего generation,
  закрываются существующим recovery как `failed/run_lost_after_restart` — это
  одновременно освобождает single-flight: зависшая запись не блокирует
  следующие слоты навсегда. Пропущенные слоты (`Missed` после grace)
  подтверждаются тестом: событие `automation.schedule_missed` видно в истории
  и не смешивается с запусками.

## Зависимости

- **Blocking:** [План 205.1](./205-1-core-scheduled-tasks-user-surface.md).
- **Optional:** [План 194](./194-0-core-background-jobs-control-center.md) —
  projection detached runs остаётся независимой; настоящий этап не создаёт
  второй механизм восстановления.

## Изменяемые контракты

- `crates/evohime-local-storage/src/automation_store.rs` — `has_active_run`,
  продвижение ожидающего запуска очереди при терминации.
- `crates/evohime-core/src/ipc_bridge_automation.rs` — учёт preset-запусков в
  `automation_runs`, single-flight в poll и в `dispatch_trigger_automation`,
  публикация терминальных событий, обработка capacity, продвижение очереди.
- `crates/evohime-core/src/ipc_bridge_advanced_provider.rs` — путь ручного
  `start_invocation_preset` не публикует scheduled-события (только
  schedule-triggered запуски помечаются `trigger: "timer"`) и не участвует в
  single-flight очереди (ручной запуск без расписания сохраняет нынешнее
  поведение дедупликации по `run_id`).
- Интеграционные тесты poll-цикла в существующих тестовых модулях bridge.

## Recovery и безопасность

- CAS-курсор (`advance_schedule_slot`) не изменяется: второй generation Core не
  может переиграть тот же слот.
- `run_lost_after_restart` — честный typed исход, не подмена успешным статусом
  (соответствует правилу проекта о `unavailable`/typed ошибках).
- События остаются bounded (ограниченный payload, без inputs/секретов).

## Verification

- Тест single-flight: слот наступает при активном запуске → создаётся ожидающий
  `queued`-запуск; терминация активного запуска → ожидающий стартует; два
  наложенных слота при занятой очереди → `automation.schedule_skipped
  { reason: "overlap_queue_full" }`, третьего ожидающего нет.
- Тест: `automation.trigger` при активном запуске той же definition →
  `accepted: false, error_code: "already_running"`, записи запуска не создано.
- Тест: параллельность невозможна — для одной definition одновременно
  существует не более одного запуска в состоянии `starting`/`running`
  (инвариант проверяется на последовательности poll + trigger + терминаций).
- Тест: workflow-прогон планировщика завершается успешно → в журнале есть
  `run_started` и `run_finished { outcome: "succeeded" }` с одинаковым `run_id`,
  запись в `automation_runs` переведена в терминальное состояние.
- Тест: ошибка инстанцирования/дрейф пресета → `run_finished { outcome: "blocked" }`
  с `error_code` (`workflow_definition_drift`, `preset_drift_or_rebinding`, `needs_migration`).
- Тест: capacity exhausted → `blocked/capacity_exhausted`, повторный poll не
  создаёт второй запуск, очередь не продвинута принудительно.
- Тест: рестарт Core между admit и терминацией → recovery закрывает прогон
  корректным исходом, дублей по idempotency_key нет, single-flight освобождён
  (следующий слот запускается).
- Тест: `Missed`-слот после grace → `automation.schedule_missed`, запуска нет.
- Узкие прогоны: `cargo test -p evohime-core automation`,
  `cargo test -p evohime-local-storage` (без полных сборок — правило 4).

## Release evidence

- Зелёный `cargo test -p evohime-core` (automation-фильтры) в CI; фрагмент
  подтверждения добавляется в `docs/release-evidence.md` на Этапе 4.

## Rollback

- Откат коммита этапа возвращает поведение «только `preset_blocked`»; схема БД
  и протокол не меняются, курсоры и записи совместимы в обе стороны.

## Кандидат проверки в CI

Миграция 193 добавляет политику чатов и неизменяемую связь запуска расписания с существующим workflow. Сохранение расписания и режима атомарно; повторная доставка проверяет идентичность владельца, пресета, рабочей папки и слота. Core связывает запуск, его узлы и событие начала в одной транзакции. Терминальное событие строится по сохранённому состоянию workflow, а не по возврату драйвера; ожидание, незавершённое выполнение и прерывание не считаются успехом. Повторная сверка состояния не переисполняет задачу. Полная история в automation_runs, single-flight и очередь требуют отдельной приёмки.
