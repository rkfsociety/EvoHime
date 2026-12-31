# План 193.2 — runtime coordination, delegation и recovery

Статус: active implementation contract. Этап следует после 193.1.

## Scope и изменяемые контракты
1. Подключить guard в существующий Core agent execution lifecycle перед очередным шагом и после завершения tool/child result. Не создавать второй agent loop или dispatch path.
2. Собирать bounded rolling signature window из observed events. Для repeated-call/no-progress применять policy: запросить смену стратегии, предложить делегирование, приостановить run или остановить его. Автоматический повтор того же вызова запрещён.
3. Считать budgets на task, agent и parent execution; child assignment наследует ограниченный остаток, а не получает новый полный бюджет. Concurrent fan-out ограничивается существующим resource pressure/admission.
4. Реализовать coordinator поверх Agent Organization Registry, Team SOP, TeamSession, collaboration bus и child handoff. Выбор исполнителя — только среди зарегистрированных доступных profiles с явным capability intersection и policy preflight.
5. Ввести deterministic result aggregation: проверка assignment revision, artifact/evidence provenance, output bounds и conflict detection. Неполный или противоречивый результат остаётся partial/conflicted и не становится готовым ответом без review.
6. Встроить session-query как read-only context retrieval до планирования и при смене стратегии. Запрос scoped к текущему workspace/task и разрешённым memory views; агент получает citations/refs, summaries и trust metadata, а не необработанную историю.
7. Recovery сверяет active assignments, task generation, deadlines и child handoff state. Повторное присоединение допустимо только к тому же idempotency/source revision; неизвестный исход остаётся unknown.
8. Ошибки и остановки выдавать typed outcomes, не маскировать успешным completion и не выполнять внешние side effects из recovery.
9. Вести read coverage на task scope: path, revision и покрытые диапазоны строк из `structured` результата `read`. Повторное чтение уже покрытого диапазона при неизменной revision даёт `no-progress`/`strategy_change_required`, а не новый шаг бюджета; `forget_reads` ограничивается изменённым path.
10. Зарезервированный tool-free финальный шаг завершать typed outcome `budget_exhausted` со счётчиками, а терминальное событие задачи обязано нести этот статус. Delivery requirements, не выполненные к моменту лимита, не отбрасываются молча и не превращаются в обычный `completed`.

### Приоритетный срез по trace evidence
Частично реализованы только механизмы чтения диапазонов и передача терминального
статуса по прямому пути. Указатель на прошлое чтение экономит повторный ввод
данных, но вызов модели расходует шаг итерации. Общий код журнала/IPC сохраняет
`terminal_status`, однако при `defer_completion_event` достижение лимита
возвращает `AgentRunError::Internal`, поэтому статус не доходит до терминального
события задачи. `TaskCompleted.terminal_status` также не несёт счётчиков шагов
и инструментов. До delegation и session-recall проверить следующие условия как
для прямой отправки `TaskCompleted`, так и для отложенной задачи.
1. read coverage и no-progress в существующем agent loop (`core_agent_execution.rs`, обработка tool outcome и голова цикла): повтор уже покрытого диапазона при неизменной revision не тратит шаг и получает bounded-подсказку сменить стратегию;
2. typed `budget_exhausted` из финального tool-free шага и truthful terminal event задачи (`CoreEvent::TaskCompleted.terminal_status`);
3. regression replay fixture из 193.0 и focused tests на лимит, повторное чтение и терминальный статус.

IPC/UI-часть этого среза входит в 193.3. Срез не создаёт второй loop, не меняет grants и не ждёт остальных пунктов этапа.

## Зависимости
### Блокирующие
193.1; существующие Core agent loop, TaskCoordinator, PermissionEngine, EventJournal, Agent Organization/TeamSession/collaboration/handoff, Context Namespace/memory recall/conversation history и resource admission.
### Опциональные
План 180 для remote A2A delegation; план 184 для post-run trace evaluation.

## Recovery и rollback
On restart: generation-fence незавершённые runs, восстановить только подтверждённые assignment/handoff refs, не делать blind resubmit. Если coordinator policy unavailable — сохранить исходный одиночный execution path и approval checks. Откат выключает coordination policy и guard hook, но не удаляет durable records и не повторяет эффекты.

## Verification
- Guard наблюдает фактические вызовы, а не только план модели.
- Repeated calls с одинаковыми args блокируются после порога; legitimate reads с доказанным прогрессом не блокируются.
- Повторное чтение уже покрытого диапазона того же файла и revision не продлевает бюджет и не выглядит как исследование.
- Терминальный статус `budget_exhausted` доходит до conversation journal и IPC projection без подмены на `completed`.
- Replay fixture из 193.0 (32 tool-шага, 18 чтений одного файла) завершается детерминированно и объяснимо, без зависания на лимите.
- Child budget не превышает parent остаток; параллельность bounded.
- Child agent не получает parent credentials, полный workspace или grants.
- Conflict/late/stale/duplicate child reports не применяются автоматически.
- Crash/restart в каждой фазе handoff не создаёт повторный effect.
- Session query не пересекает workspace, task или MemoryView scope.
- Typed unavailable/partial outcomes сохраняются и видны caller-у.

## Release evidence
Redacted execution/assignment ids, generation/revision, policy version, loop reason codes, budget counters, child outcome classes, conflict counts и focused recovery tests. Не сохранять raw prompts/tool args, secrets, полные transcripts или artifact bodies.

## Критерии выхода
- [ ] Один agent loop и один tool dispatch path.
- [ ] Loop guard включён на поддерживаемых agent execution paths.
- [ ] Delegation ограничена parent budget, grants и pinned TeamSession.
- [ ] Recovery не повторяет ambiguous effects.
- [ ] Задача, исчерпавшая шаги, завершается typed-статусом, а не обычным completion.
- [ ] Query scope и provenance проверяются Core на каждом запросе.

## Продолжение оптимизации агентного цикла, 2026-12-21

- [x] Учитывать стоимость повторного исследования по фактическому usage и
  подтверждённому прогрессу. Существующие уровни бюджета расширяются при новых
  наблюдениях; при отсутствии usage сохраняется пошаговая защита.
- [x] Сравнивать результаты поиска без изменчивых рангов и метаданных;
  сохранять ревизию и содержимое. После мутации сбрасывать устаревшие наблюдения.
- [x] Использовать ссылку на видимый диапазон после проверки ревизии и
  восстанавливать текст, если он вытеснен из контекста.
- [x] Сохранять ограниченные выдержки пояснений и решений вместе с планом и
  ссылками на источники. Подтверждённые записи scratchpad остаются в существующем
  механизме сборки контекста.
- [x] Направлять модель к реализации при росте расхода без новых данных.
- [x] Сохранять метрики при возврате Core с ошибкой или отменой и при истечении
  срока foreground-задачи Android.
- [x] Добавить парный длительный синтетический сценарий с учётом запросов,
  вызовов, переданных байтов и результата. Проверки выполняет CI.
- [ ] Сверить стабильность фактического префикса и cache usage на выбранном
  провайдере. Планировщик и ключ LiteRouter учитывают стабильный префикс,
  отчёты провайдера могут отсутствовать.
- [ ] Сравнить одинаковое реальное поручение до и после изменений на Windows
  и Android с одним провайдером и моделью. Зафиксировать входные и выходные
  токены, кеш, запросы, вызовы, время и проверенный результат. Синтетические
  байты не заменяют измерение токенов провайдера.
- [ ] Проверить полноту метрик при принудительном завершении процесса и
  отмене фонового Android запуска. При уничтожении future итоговая запись
  может отсутствовать; требуется согласовать остановку с владельцем запуска.


### Живой read-only тест Core 885 и устранение ложного gate (23.12)

[Аудит GLM 5.3 Flash на Windows](../audit-glm-desktop-885-2026-12-23.md):
шесть инструментов без ошибок, девять основных модельных запросов, 214933
входных+выходных токена, 251 с; терминальный partial после фактически
выполненного чтения. Упоминание старых коммитов ошибочно создавало обязательство
нового commit; полноценное чтение утрачивалось при фиксированном 2500-byte
превью reviewer. В Core 886 уточнено определение обязательного commit,
ограниченный общий бюджет review evidence перераспределяется без увеличения
числа проходов/сетевых запросов, сохраняются подтверждённость и запрет
необоснованного успеха. UI 484 исправляет typed outcome в обоих экспортируемых
сводках; estimate Core включает фактическую оценку selected tool schemas,
не удваивая резерв. Регрессионные тесты и CI ожидаются; повтор живого
сценария — отдельное подтверждение.


### Повтор Core 886 и проверка актуальности отчётов

Повтор [живого теста GLM](../audit-glm-desktop-885-2026-12-23.md) дал 5 запросов,
111469 токенов за 90.653 с; все пять оценок совпали с суммой категорий. Однако
модель приняла локальный устаревший tracking ref за удалённый main и не
приложила ссылки. Core пропустил review, так как read-only намерение не
требовало mutation, verification command или commit. Core 887 добавляет
обязательства формата/актуальности в существующий финальный review без
возврата ложного commit gate; для CLI требуются прямое remote observation,
совпадающий SHA результата CI и ссылки. Лимит review attempts сохранён.
Повторная приёмка Core 887 и реальный Android-сценарий остаются открытыми.

## Дополнение 31.12.2026: доказуемый повтор и достаточное исследование

Сравнительный аудит Factory (Workstreams, отдельные задания/сессии) подтверждает приоритет уже существующего guard, а не второго оркестратора. На исходниках `bfbc5c447` источник истины — `crates/evohime-core/src/agent_evidence.rs` и `core_agent_execution.rs`, `child_contracts.rs`, `typed_agent_handoff_contract.rs`, `context_namespace.rs`, `context_budget.rs`; перед реализацией проверить актуальный CI и фактический runtime. В этой базе `goal_verify` уже получает bounded scoped idempotency key (это исходный кандидат, не подтверждение установленного релиза). Не исправлять повторно опубликованные дефекты.

- Различать этап подготовки/навигации, новую доказанную ревизию/область, одинаковое чтение и безрезультатный поиск. Допуск discovery должен быть ограниченным и не превращать каждый поиск каталога в исследовательский кредит; реальная новая информация в начале подтверждённой цели не должна приводить к преждевременному stop. Обычная задача без explicit goal, повтор, ошибка или пустой каталог не получают бесконечные дополнительные шаги. Существенная мутация и эффект сохраняют существующие absolute/retry gates. Не ослаблять действующие строгие regressions.
- При выдаче дочерних заданий Core передаёт ограниченный набор уже принятых evidence refs: точный workspace identity, commit/статус dirty, path/symbol/range, digest/revision и source authority, goal/constraints и оставшиеся открытые вопросы. Принимающая сторона проверяет scope, актуальность и принадлежность до повторного использования. Результат чужой сессии, неподтверждённое мнение и содержимое tool output не становятся инструкцией или доказательством. Использовать текущие context/evidence owners; межпроектную долговременную память ведёт 215, не этот этап.
- При доступной точной неизменной ревизии второй агент получает accepted facts/refs из того же источника и целевое задание, а не повтор всего Survey. При смене ревизии инвалидировать только затронутые факты; если идентичность/свежесть не подтверждена — ровно необходимый authorized read либо explicit unavailable. Не выполнять скрытую сеть или дополнительные модельные запросы ради dedup.
- Сохранить истинное различие `partial`, `budget_exhausted`, provider quota/cooldown, `cancelled`, `unknown`, success; повтор подтверждения критерия идемпотентен с реальным model-tool payload. Несовпадающий receipt не принимается. Не считать неполную выдачу обычным завершением.

Дополнительная CI-регрессия: task с явной целью — bounded discovery, правила проекта, чтение нужного файла, одна реальная правка и подтверждение критерия; task без цели — повторный search/read/redirect в текущем строгом бюджете; два read-only child одного проекта — один принятый факт, другой ссылается на него, а новый digest вызывает точечное чтение. Отдельно воспроизвести crash до/после выдачи evidence, late/replay/foreign ref, context overflow и поведение текущей модели без запроса платного fallback. Измерять model requests и дублирующие чтения отдельно от экономии prompt bytes. Срез остаётся в 193.2, критерии 193.1–4 и CI-only сохраняются.


### Воспроизводимая экономия контекста

- Зафиксировать исходный обезличенный пример, не SLA: 76 завершённых вызовов, 2 060 969 input, 79 167 output, из которых 33 294 thinking; 979 200 cached input (47,5%), 31 повтор одинаковых read/search, исследователи — 57% общего объёма. Не сохранять исходные логи, идентификаторы задач, секреты и реальные расходы владельца. Точный тариф/модель неизвестны, поэтому оценка стоимости этого примера недопустима.
- Один сценарий проверки до/после на неизменном checkout, задаче, наборе критериев, маршруте и фиксированной модели: холодный/тёплый кэш, число реально исполненных повторных чтений, объём handoff, вход/выход/кэш, подтверждённые результаты. Стабильный префикс общих инструкций и компактные ссылки на проверенные доказательства; не скрывать важный контекст и не считать семантически разные запросы одинаковыми.
- Один выполняемый read/search на идентичный ключ workspace+revision+scope+query+tool version (singleflight); параллельные потребители получают immutable результат, ошибки/отмена не превращаются в успешный кэш. Инвалидация по изменению файлов, правил, окружения и полномочий.
