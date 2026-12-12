# План 184.2 — Core capture, evaluation lifecycle и recovery

Статус: active implementation contract. Этап следует после overview 184.0 и предыдущих этапов этого направления.

## Scope и изменяемые контракты

Подключить existing journal/ledger events к Core normalizer, partition по run/attempt, freeze trace и запускать pure evaluator; report связать с trace+contract hashes.

Изменяемые контракты: расширение `RunScope` variant-ом с benchmark
run/attempt identity (см. Capture design) и production integration
`append_ledger_event_with_node_transition` на receipt-tracked terminal path.

Non-goal этого плана: ordinary ToolAgent loop без receipt tracking. Он не
пишет typed `ExecutionEventV1` и остаётся вне capture: для таких runs trace
не собирается и попытка оценки даёт unavailable/partial → not pass, а сам
run продолжает идти текущим digest-only путём. Digest-only — не только
rollback-режим (см. 184.0), но и default для uncaptured runs. Покрытие
ordinary loop — отдельное расширение за границами плана 184.

## Зависимости

### Блокирующие

Блокирующие: этап 184.1, sequence, benchmark attempt identity, cancellation/recovery.

### Опциональные

Интеграции, обозначенные опциональными в overview, не блокируют базовый контракт этого этапа.

## Реализация на 2026-12-12

Core проверяет отдельное действие терминала в receipt_trace.rs. События
ReceiptAttempt связаны по run_id и action_id, а их порядок задаёт
events.sequence_id. Подписанная квитанция подтверждает завершение действия.
Она не является идентификатором эффекта workflow. Добавлены проверки двух
перемежающихся действий, потери событий и повторной оценки. CI ожидается.

Для Tool/McpTool адаптер пишет ToolCall через append_workflow_dispatch.
Этот путь использует ту же транзакционную запись события и ссылки, что
append_ledger_event_with_node_transition. Узел уже переведён в Running
в begin_attempt, повторный переход нарушил бы контракт. После принятия
результата workflow_trace.rs сверяет имя и аргументы вызова с графом.
Вторая версия проверки охватывает цепочку попыток до успешного результата.
Допустимы предшествующие execution_failed с тем же входом и отпечатком
вызова. Для защищённого узла проверяется запрос и решение реестра до
первого вызова. Пропуски, таймаут и неизвестный исход не дают pass.

Для подтверждённого терминала ReceiptRuntime создаёт dispatch_effect_id
при старте. В terminal-receipt-v2 он связывает вызов, наблюдение и квитанцию.
Подтверждается возврат команды, но нет свидетельства изменений на стороне
внешних сервисов. Адаптер интеграций пока поддерживает только fixture.echo.

Для live matrix с `trace_fixture` Core запускает attempt через `ToolAgent`.
Локальный маршрут объявляет только `read`, `read_many`, `glob`, `grep` и
`file_stat`; endpoint loopback-only и без credential. На каждый attempt
создаётся отдельный временный workspace, разрешён только `FilesystemRead`, а
Core ограничивает число tool-шагов и output tokens настройками challenge/model.
Attempt/run identity проходит через receipt-tracked путь в существующий typed
ledger; snapshot собирается из записанных событий и подписанных квитанций.
Обычные ToolAgent runs остаются вне capture, а challenges без trace fixture
сохраняют прежний digest-only путь. Локальные build/test запрещены правилами
проекта; CI-проверка ещё не подтверждена, поэтому этап остаётся active до
проверки критериев выхода.

## Исходный аудит (2026-11-14)

До подключения normalizer проверены фактические источники событий:

- Обычный ToolAgent loop публикует `CoreEvent::ToolStarted`/`ToolOutput`
  и модельные diagnostic events, но не пишет typed `ExecutionEventV1` для
  каждого вызова инструмента. Эти payloads нельзя напрямую копировать в
  redacted trace.
- Receipt-tracked terminal path записывает typed `ToolCall`/`ToolReceipt`
  events, но использует `RunScope::Standalone` и `attempt_id=None`; этого
  недостаточно для benchmark attempt partition.
- `workflow_node_attempts` и `workflow_run_events` уже содержат attempt ids
  и монотонную per-run sequence. Однако поиск call sites
  `append_ledger_event_with_node_transition` на текущем checkout находит
  определение и storage tests, но не production integration.

Следующий безопасный шаг — добавить metadata-only capture на существующей
Core tool/effect boundary и связать его с typed execution ledger, сохранив
redaction до hash и существующую recovery/unknown-outcome семантику. Только
после появления authoritative run/attempt/action/approval/effect ids следует
строить normalizer и evaluator lifecycle. Не добавлять отдельный trace store,
не переиспользовать raw tool output и не синтезировать отсутствующие ids.

## Capture design: источники authoritative ids

Capture подключается через расширение receipt-tracked terminal path —
именно он уже записывает typed `ToolCall`/`ToolReceipt` events. Изменения:

1. `RunScope::Standalone` расширяется variant-ом с benchmark run/attempt
   identity, чтобы receipt-tracked path писал
   `attempt_id` из benchmark attempt, а не `None`. Допустимая альтернатива —
   только отдельный typed carrier с теми же полями (run/attempt id и
   source), добавляемый в том же изменении контракта `RunScope`; это
   фиксируется в коде и тестах этапа. Новый слой событий не
   создаётся.
2. Production integration `append_ledger_event_with_node_transition`:
   tool/effect boundary в receipt-tracked path вызывает его для каждого
   typed event, опираясь на монотонную per-run sequence из
   `workflow_run_events`; для workflow-запусков — partition по
   workflow node attempt (`workflow_node_attempts`), для standalone — по
   run/attempt. Дублирующего ledger-пути не появляется.
3. Approval/effect ids берутся из существующих approval и effect ledger
   owners; capture их не синтезирует и не кэширует отдельно.

Критерии готовности capture вынесены в «Критерии выхода» ниже и
проверяются при закрытии этапа через Verification.

## Recovery и rollback

Frozen trace переоценивается идемпотентно; partial trace remains Interrupted; evaluator error typed failure; no unknown-effect retry. Общий rollback/disable и правила destructive data cleanup — в 184.0.

## Verification

Integration: observed/wrong sequence/args, approval denied then effect, retries, cancellation, report idempotency, partition по benchmark run/attempt (для workflow-запусков — по workflow node attempt, см. Capture design).

## Release evidence

Общие правила и состав evidence — в 184.0; для этого этапа дополнительно фиксируются capture integration evidence и подтверждение partition двух attempts. Не выдавать плановые проверки за выполненные.

## Критерии выхода

- [ ] Каждый typed `ToolCall`/`ToolReceipt` на receipt-tracked path несёт non-None run/attempt id, монотонный sequence и связанные approval/effect ids из авторитетных owners; integration-тест показывает partition двух параллельных attempts без перекрёстных событий.
- [ ] Ordinary ToolAgent loop остаётся вне capture и продолжает digest-only путь; попытка оценки его runs даёт typed unavailable/partial, не pass.
- [ ] Verdict вычисляется только из observed normalized trace и не изменяет policy.
- [x] Внутренние ссылки разрешаются и git diff --check проходит.
- [ ] Canonical docs обновляются только после подтверждённого поведения.
