# План 185.2 — turn runtime, persistence и recovery

Статус: active implementation contract. Этап следует после overview 185.0 и предыдущих этапов этого направления.

## Scope и изменяемые контракты

Оркестрировать bounded turns через existing Core runtime/Tool Simulation Runtime; committed turn checkpoints в существующем benchmark/evidence store.

## Зависимости

### Блокирующие

Блокирующие: 185.1, Tool Simulation Runtime, workflow/child and idempotent persistence.

### Опциональные

Интеграции, обозначенные опциональными в overview, не блокируют базовый контракт этого этапа.

## Реализованный срез: durable turn journal

Core 902 / Android 189 (опубликованы: [Core CI](https://github.com/rkfsociety/EvoHime/actions/runs/51488290663), [Android CI](https://github.com/rkfsociety/EvoHime/actions/runs/51488179924), [manifest 1185](https://github.com/rkfsociety/EvoHime/releases/tag/compatibility-v0.0.1185)) добавляет метаданные synthetic turns
в существующий benchmark store и facade evaluation. Новая аддитивная
таблица, не новый владелец задач: ключ run/attempt/position, SHA-256
замороженного snapshot, узла и входа. Резервирование атомарно до dispatch,
только для running run и незавершённой попытки. Повторный begin не даёт
разрешения dispatch; следующая позиция требует committed predecessor
с совпадающим snapshot и ожидаемым узлом. Максимум 32 позиции.
Commit неизменяем, точный повтор возвращает ExactReplay; изменённая
идентичность, evidence или закрытый run отклоняются. Хранятся только
digest типизированного перехода/trace и ожидаемого следующего узла,
не сообщения, выходы инструментов или ключи. Pending после сбоя
не считается завершением и не допускает повторного dispatch.

Таблица устанавливается при обычном startup, а при restore старого
архива того же schema version — на проверенной staging-копии, до swap.
Версия SQLite остаётся 189. Регрессии: reopen pending, duplicate commit,
изоляция snapshot и попыток, terminal/closed run, предел 32,
совместимость старого backup. Это пока storage contract, НЕ живой
runtime: scoped synthetic approval, вычисление/проверка authoritative
trace и transition, восстановление из committed checkpoint, интеграция
Core и end-to-end испытания остаются открытыми.

## Реализованный срез: Core turn claim и верификация evidence

Core 903 / Android 190 (опубликованы: [Core CI](https://github.com/rkfsociety/EvoHime/actions/runs/51492925188), [Android CI](https://github.com/rkfsociety/EvoHime/actions/runs/51492816473), [manifest 1186](https://github.com/rkfsociety/EvoHime/releases/tag/compatibility-v0.0.1186)): journal внутри FrozenScenario
использует существующий benchmark store. In-process claim не клонируется
и создаётся только после нового durable reservation. Scope трейса
включает run/attempt/позицию/snapshot/node/input; вход связывает actor
message, owner input digest и предыдущий committed transition. Перед
следующим шагом проверяются сохранённый snapshot, точный trace digest,
типизированное наблюдение и переход заново, по реальному retained trace,
а не одному сохранённому hash. Pending, отсутствующее/изменённое evidence,
чужой trace, противоречивое terminal state и terminal predecessor
останавливают продолжение. Вызов существующего fixture interceptor через
claim ограничен числом попыток, перепроверяет running/pending и изолирует
idempotency по turn scope; Real/Emulated и неподтверждённая capability
не разрешаются. Нет принятия approval/effect событий до отдельного
synthetic approval contract; scripted Satisfied не является вердиктом
независимого trace evaluator. Никаких provider calls или нового scheduler.

Четыре regression tests: восстановление подтверждённого перехода после
reopen, недоверенный/изменённый/cross-attempt trace и pending,
terminal/approval/unlisted fixture, bounded calls + cache isolation.
Live owner capture/evidence retention, синтетические approvals, обработка
cancellation races, модельные шаги и интеграция с existing matrix/CLI
ещё не включены. Доказательство перехода передаёт доверенный Core owner,
не actor/model text. Полный сценарий ещё не принят.

## Реализованный срез: сохранение redacted proof material

Core 904 (не опубликован, CI выявил регрессию миграции; исправление в Core 905): один nullable столбец существующего
benchmark turn journal хранит версионный envelope типизированного
наблюдения, узла и redacted ExecutionTrace 184. Новый commit атомарно
сохраняет proof вместе с digest перехода и трейса; точный повтор
сравнивает и payload. Не сохраняются исходные сообщения, аргументы
или результаты инструментов. Идентификаторы должны быть bounded opaque
IDs, без путей и свободного текста; сериализация ограничена 64 KiB
на один шаг (32 шага, максимум 2 MiB на попытку). Debug не печатает
payload. Слишком большой или некорректный proof не превращается
в committed checkpoint.

После reopen Core восстанавливает только точный committed proof,
повторно проверяет schema/version, run/attempt/позицию/snapshot/input,
typed observation, trace digest, переход и следующий узел.
Pending не повторяется. Устаревший digest-only checkpoint требует
отдельный точный retained trace, иначе blocked; повреждённый новый
proof не обходится внешним evidence. Новые поля добавляются в
существующей startup/backup staging schema installation под writer lock;
номер schema 189, старые записи и архивы сохраняются.
Регрессии: автоматический resume с реальным retained proof,
tamper/legacy, path/oversize, atomic exact replay, additive migration
и backup restore. Это durable storage + binding; authoritative
model/capture owner, scoped synthetic approval, budgets, cancellation
и независимая оценка/интеграция matrix остаются открытыми.

## Регрессия установки схемы и исправление

[Core 904 CI](https://github.com/rkfsociety/EvoHime/actions/runs/51497438245)
и [Android 191 CI](https://github.com/rkfsociety/EvoHime/actions/runs/51497219741)
выявили ошибку SQLite `cannot start a transaction within a transaction`.
Legacy migration v042 вызывает существующий benchmark_store installer
внутри общей migration transaction; новый аддитивный installer ошибочно
открывал ещё одну immediate transaction. Подтверждено по логам:
129 тестов local-storage, 253 Core unit tests и 9 Android native tests
не прошли; основной повторяющийся сбой — открытие БД. Core 904 и APK 191
не опубликованы; manifest 1187 сохранил предыдущий Core 903.

Core 905 / Android 192 (опубликованы: [Core CI](https://github.com/rkfsociety/EvoHime/actions/runs/51501792176), [Android CI](https://github.com/rkfsociety/EvoHime/actions/runs/51501707654), [manifest 1188](https://github.com/rkfsociety/EvoHime/releases/tag/compatibility-v0.0.1188)) сохраняют границу
владельца транзакции: при активной внешней транзакции выполняется только
DDL, без собственного BEGIN/COMMIT; вне неё missing schema создаётся
атомарно под immediate transaction, готовая по-прежнему проверяется чтением.
Три регрессии: фактический путь v042 commit и rollback
(включая schema user_version), добавление столбца внутри внешней
транзакции с rollback и повторной установкой без потери старых строк.
Не изменены данные пользователя, проверки целостности, версия схемы
или условия доказательного восстановления сценариев.

## Реализованный срез: exact synthetic approval

Core 906 / Android 193 (опубликованы: [Core CI](https://github.com/rkfsociety/EvoHime/actions/runs/51506279009), [Android CI](https://github.com/rkfsociety/EvoHime/actions/runs/51506170827), [manifest 1189](https://github.com/rkfsociety/EvoHime/releases/tag/compatibility-v0.0.1189)) добавляет одноразовое решение trusted
simulation owner в существующую claimed turn. Предшествующее committed
наблюдение ApprovalRequired обязано иметь ровно один denied ToolCall
с точным tool/input digest; неоднозначный gate не продолжает сценарий.
Обычный fixture dispatch из gated successor запрещён. Explicit deny
завершает решение, а approve допускает ровно matching frozen fixture
при уже granted capability, matching run/policy, Fixture/DryRun only.
Не повышает права, не использует production permission/adapter,
Real/Emulated запрещены. Неудачные попытки расходуют bound.

После успешной fixture resolution создаётся receipt digest c текущим
turn scope, predecessor gate scope, policy, fixture, exact request,
contract и output hashes. Trace ApprovalGranted допускается только
с этим receipt и до ровно одного matching successful ToolCall; чужой
или отсутствующий receipt, другие successful calls и EffectCommitted
отвергаются. Gated turn без receipt не может сообщить Completed или
успешный tool call. Version 2 retained proof + transition digest
включают synthetic receipt; без approval сохраняется v1, старые
совместимые доказательства остаются читаемыми. Отказ/pending/cancel
не дают real fallback. При восстановлении receipt проверяется по
frozen snapshot, scope, trace и immutable hashes; полный replay цепочки
предшественников/независимая aggregate evaluation ещё впереди.

Четыре регрессии: exact approval и восстановление proof после reopen,
denial/no capability/no completion без receipt, one-shot и cross-attempt,
ambiguous gate. Это отдельный безопасный fixture-only contract, не
готовая runtime модель реальных разрешений: authoritative capture,
per-turn budgets/cancellation, интеграция matrix/CLI и trace verdict
остаётся открытой.

## Реализованный срез: full committed chain

Core 907 / Android 194 (опубликованы; все 9 CI зелёные): один bounded query существующего
benchmark store читает не более 32 ordered checkpoints, проверяет
отсутствие пропусков, snapshot каждого шага и предел evidence.
Перед resume и recovery повторно проверяется вся committed chain,
а не только её последний узел: initial node, переходы, trace/receipt
hashes, ожидаемый следующий узел, связь synthetic approval с точным
предыдущим denied gate (scope/tool/input). Gated completion без
receipt и approval без предыдущего gate отвергаются. Pending, missing
or corrupted prior proof и terminal predecessor исключают dispatch.
Legacy digest-only последний checkpoint требует externally retained
точного proof; отсутствующие более ранние proof не подменяются.
Owner input envelope остаётся trusted digest, raw model context не
сохраняется. Ограничения модели/времени и actual capture owner остаются
открытыми. Сценарий оценивается отдельно в существующем [плане 185.3](185-3-core-behavioral-simulation-harness.md).

## Границы исполнения и захват ответов

Core 969 и 970 добавили монотонный срок шага, сверку упорядоченных
успешных вызовов с фактическими разрешениями fixture и ограничение
числа вызовов при проверке истории. Подтверждены сборки
[Core 969](https://github.com/rkfsociety/EvoHime/actions/runs/52023405852)
и [Core 970](https://github.com/rkfsociety/EvoHime/actions/runs/52024751334).
При просрочке обычный commit запрещён, неоднозначный шаг остаётся pending.

Новый путь ScenarioCapture принимает только упорядоченные ответы
CoreEvent::ModelTrace от доверенного синтетического адаптера с task_id,
равным trace_scope шага. Перед ответом адаптер получает остаток бюджета
через output_limit. Отсутствие расхода, превышение лимита, повтор итерации
или незакрытые вызовы исключают успешное завершение. В журнал попадают
дайджесты ответов и события точных fixture без текста модели.
Проверка идентичности выбранной модели остаётся обязанностью владельца
selection_hash. Путь не вызывает провайдер и не запускает адаптер сам.
Бюджет и упорядоченная запись ответов проверены в [Core 972](https://github.com/rkfsociety/EvoHime/actions/runs/52028180737).

ScenarioCapture записывает отмену до первого ответа и при ожидающем вызове,
запрос подтверждения и решение по точному инструменту и входу после
восстановления. Отказ допускает только терминальный Failed или Inconclusive.
Отсутствие fixture и ошибка контракта ответа используют разные типизированные
переходы. Real и неоднозначные ошибки не передаются адаптеру повторно.
Интеграция с исполнителем и передача метрик в Matrix остаются открытыми.

## Подтверждённый синтетический этап

Синтетический шаг входит в `ToolAgent::run_once_with_cancellation` до
подготовки рабочего контекста. Отдельный реестр и фиксированный Mock
исключают рабочие маршруты. Приёмник работает одновременно с отправителем,
оставляет один ответ и ограничивает очередь 64 событиями, всего 512 на шаг.
Оба пути используют общие функции нормализации имён, проверки видимого
ответа, выбора между вызовами и завершением, проверки лимита и решения
по разрешению. Уточнение по JSON, источник решения о доступе, отсутствие
записи и исполнение fixture синтетические. Это не проверка полного рабочего
цикла, живого preflight, интерфейса разрешений или реального провайдера.
Только ScenarioCapture может исполнить вызов через Tool Simulation Runtime.
Выделенный журнал Benchmark хранит резервирование хода и отдельные
идентификаторы вызовов перед действием. Схема рабочей базы не меняется.
Порядок запуска приведён в [185.3](185-3-core-behavioral-simulation-harness.md).

## Recovery и rollback

Resume только с committed turn при matching hashes; ambiguous mid-turn не повторяется; no network or real adapter.

Rollback/disable сохраняет действующие policy и ранее записанные данные; destructive data cleanup требует отдельного migration contract.

## Verification

Integration: clarification, approval, failure/retry, injection, unavailable fixture, cancellation, no-real-fallback, duplicate commit.

## Release evidence

Зафиксировать schema/contract versions, focused test/CI evidence, migration/compatibility result, bounded diagnostics и подтверждение recovery/security invariants. Не выдавать плановые проверки за выполненные.

## Критерии выхода

- [ ] Tool Simulation Runtime остаётся effect interception owner; его ephemeral cache не считается durable.
- [ ] Внутренние ссылки разрешаются и git diff --check проходит.
- [ ] Canonical docs обновляются только после подтверждённого поведения.
