# План 193.0 — Core-owned agent coordination, loop guards и session recall

## Android/GitHub, 2026-12-21

В `portable_agent` добавлен учёт перекрывающихся диапазонов и новых находок,
проверка SHA перед повторным использованием и смена стратегии при простое.
Подготовленный план остаётся заблокированным до подтверждения публикации.
Границы и измерения описаны в [аудите](../audit-eva-self-work.md).
Проверка фактического расхода на устройстве остаётся открытой. Остальные части
плана координации и поиска по сессиям сохраняют прежний статус.

Статус: active implementation contract. Направление расширяет существующие Core-owned agent/team/context owners; этот документ не означает, что новые гарантии уже реализованы.

## Цель
Повысить надёжность автономной работы Евы: ограничивать повторяющиеся и бесполезные tool loops, координировать делегированные задачи между агентами и возвращать релевантный подтверждённый контекст предыдущих сессий. Результаты должны быть наблюдаемыми, bounded и объяснимыми; делегирование и извлечение контекста не дают агенту дополнительных прав.

## Основание checkout
Уже существуют Persistent Agent Organization Registry (schema 92), Agent Role Profiles/Team SOP и immutable TeamSession snapshots, Causal Collaboration Bus, child handoff, Context Namespace, Memory Views & Adaptive Recall, conversation/event history, durable background execution и workflow runtime. План использует их как источники истины. Он не создаёт второй team registry, collaboration bus, memory/session store, scheduler или tool dispatcher.

## Реализованная часть и ближайшая проверка

В `core_agent_execution.rs` повторное чтение уже покрытого диапазона может
вернуть указатель на предыдущий результат (`read_coverage_no_progress`).
Сам вызов модели по-прежнему расходует шаг.
Если на финальном шаге остались невыполненные требования к результату или
остановился шаг его выдачи, Core задаёт типизированный статус
`budget_exhausted`; неполный результат без исчерпания получает `partial`.
При отложенной отправке события координатор сохраняет этот статус в результате
попытки, а не записывает возвращённый текст как успех. Финальное решение внешней политики также не заменяется успешным ответом модели. Жёсткое исчерпание
бюджета останавливает продолжение, в том числе созданную в ходе задачи цель,
без запуска дополнительных проверок. Неполная попытка может продолжиться
в пределах уже разрешённой политики, но не отмечает проверки, checkpoint и
итоговый run завершёнными. Счётчик elapsed_ms берётся из фактической
длительности попытки; доступные счётчики модели/инструментов остаются в
аудите Core, не вычисляются из текста. Read-only run_agent явно передаёт
статус неполного результата родителю. Добавлен тест ограниченной цели, в
котором partial продолжает выполнение, а budget_exhausted не запускает
следующую попытку. CI и повтор исходного прогона ещё требуют подтверждения;
план 193 не закрыт.

## Kimi 872: следующий regression slice (2026-12-22)

После аудита [Kimi Core 872](../audit-kimi-desktop-872-2026-12-22.md)
сохранён неизменяемый разрешённый исходный набор схем: временный cooldown
или фильтр восстановления больше не уничтожает его для дальнейших шагов.
Discovery возвращает только разрешённые для активной роли схемы и не
обходит фактический набор инструментов шага. При вызове отсутствующего
инструмента подсказка направляет в доступный tool_search или к альтернативе.

Обычная многоэтапная задача не требует обязательной постоянной цели.
Для явной цели после тайм-аута допускается один повтор проверки с исходными
аргументами. Проверка уже сохранённой цели остаётся возможной; изменённые
аргументы и дальнейшие повторные model review отклоняются. Лимит шагов,
тайм-аут, разрешения и существующий provider gateway не расширяются.

Регрессии добавлены в CI, не запущены локально. Новый прогон именно на
Kimi, долгий Android Hive и восстановление во время фактического лимита
провайдера остаются критериями открытой приёмки. Не закрывать план 193.

## Trace evidence 2026-11-17
Наблюдаемый прогон (`deepseek-flash`, workspace `D:\github\EvoHime`) исчерпал
бюджет шагов и всё равно был записан как завершённый:
- 33 model call: 32 tool-capable шага и один tool-free финальный шаг
  (`tools_count=0`) при `DEFAULT_TOOL_ITERATIONS = 32`;
- 34 tool call, все `ok`; 18 из 20 вызовов чтения файла (`read`, тогда
  `filesystem_read`) — один и тот же
  `crates/tool-runtime/src/registry.rs`, включая три вызова с идентичными
  аргументами; ещё 6 из 7 поисков (`grep`, тогда `filesystem_search`) — тоже по
  `tool-runtime`;
- 189 812 байт tool output, контекст вырос с 14 206 до 73 241 токена
  (окно 108 800), компрессия не включалась;
- после единственной записи файла (`write`, тогда `filesystem_write`) 27 шагов не
  изменили ни одного файла;
- в том прогоне события о лимите не было в conversation journal: `task.iteration_limit_final_answer`
  писалось только в `logs/model-trace.jsonl` (`core_agent_execution.rs:1137-1147`),
  а терминальное событие проецировалось как `status=completed`
  (`ipc_bridge_ambient_transport.rs:43-52`).

Прогон считается обязательным regression fixture для 193.1–193.4 и не является
доказательством того, что guard уже реализован.

## Граница
- Loop guard работает в Core вокруг фактического agent/tool execution и использует observed events, canonical tool identity/args hash, state/evidence revisions, read coverage и существующие budgets.
- Coordination использует существующие assignments, team protocol, TeamSession, child handoff, collaboration messages, workflow runtime и A2A bridge (план 180) в пределах текущих grants.
- Session recall — read-only query facade над conversation, EventJournal, ArtifactStore и memory/context owners. Результаты содержат provenance refs и redacted summaries, а не полный transcript, secrets или hidden reasoning.

## Изменяемые контракты
- Versioned agent-execution-guard/v1: loop signatures, progress evidence, bounded per-agent/task budgets и typed outcomes.
- Coordination contract: task/dependency identity, assignment lease/revision, handoff state, result/evidence refs и deterministic merge policy.
- session-query/v1: scoped query, bounded result count/size, time range, provenance, trust/authority metadata и explicit unavailable/partial states.
- Redacted IPC projections для guard/coordination/query status; UI не владеет состоянием и не принимает policy decisions.

## Зависимости

### Блокирующие
- ToolRegistry, PermissionEngine, durable approval/receipts, EventJournal и фактический execution lifecycle.
- Persistent Agent Organization Registry, Team SOP/TeamSession, Causal Collaboration Bus и child handoff.
- Context Namespace, Memory Views & Adaptive Recall, conversation/event history и ArtifactStore.
- Durable Background Execution Plane (план 132) и workflow runtime.
- A2A bridge (план 180) только для уже поддерживаемых external-agent flows.

### Опциональные
- План 184 усиливает regression evidence; deterministic loop guards не должны зависеть от LLM evaluator.
- План 185 может потреблять guard outcomes для multi-turn scenarios.
- Remote A2A providers не обязательны: локальная координация должна работать без сети.
- План 197 (per-chat `SessionBinding`): при наличии per-run контекста чата `child` и `TeamSession` наследуют его маршрут, модель и ограничение `PermissionMode` от родительского run.

## Recovery и rollback
Unknown/partial execution trace не считается прогрессом. После рестарта running assignments сверяются с существующими leases/generation fencing и переходят в typed unknown_after_restart/interrupted, без blind retry. Дубликат handoff не создаёт повторный эффект: используются существующие idempotency keys и source revisions. Guard может остановить/приостановить только текущий run; он не отменяет внешние эффекты и не повышает права. Rollback отключает новые guard/query projections и coordinator policy profile, сохраняя исходные records.

## Этапы
- [Этап 1 — contracts и deterministic guard/query core](./193-1-core-agent-coordination-loop-guards-and-session-recall.md)
- [Этап 2 — runtime coordination, delegation и recovery](./193-2-core-agent-coordination-loop-guards-and-session-recall.md)
- [Этап 3 — IPC, agent context и UI projections](./193-3-core-agent-coordination-loop-guards-and-session-recall.md)
- [Этап 4 — verification, release evidence и closure](./193-4-core-agent-coordination-loop-guards-and-session-recall.md)

## Критерии готовности
- [ ] Повтор одинакового tool+canonical args, повторяющиеся ошибки, oscillation и отсутствие подтверждённого прогресса обнаруживаются детерминированно; false-positive cases имеют явные исключения.
- [ ] Исчерпание бюджета шагов наблюдаемо в conversation trace: терминальный статус отличает `budget_exhausted` от обычного completion, а финальный tool-free шаг не маскирует незавершённую работу.
- [ ] Per-task/per-agent/global budgets bounded и не обходятся делегированием.
- [ ] Coordinator делегирует только зарегистрированным агентам через существующие assignment/handoff/team contracts.
- [ ] Результаты агентов проходят provenance, revision и conflict checks до объединения.
- [ ] Session query возвращает scoped, bounded и provenance-backed результаты; partial history не выдаётся за отсутствие фактов.
- [ ] Не создан новый store, scheduler, team roster, tool dispatcher или permission owner.
- [ ] IPC/UI показывают status/reason/evidence refs, не raw prompts, secrets, transcript bodies или hidden reasoning.

## Non-goals
- Неограниченный self-spawning, бесконечная параллельность или автономное изменение grants/policies.
- LLM-as-judge как обязательный runtime guard.
- Автоматическое повторение ambiguous external effects.
- Новый memory/session database или полная копия истории в prompt.
- Передача полномочий между агентами без отдельного Core authorization.

## Verification и release evidence
Плановые gates: canonical signature/progress fixtures → loop/recovery и idempotency tests → multi-agent conflict/delegation tests → scoped session query/privacy tests → IPC/UI bounds и Windows acceptance. Хранить contract/policy versions, hashes signatures/query schema, redacted outcome codes, assignment/handoff refs, provenance refs и focused CI results. Не сохранять raw prompts, chain of thought, credentials, transcript bodies или absolute paths.

## Критерии выхода overview
- [ ] Ownership и failure semantics не дублируют действующие Core owners.
- [ ] Guard fail-closed при неопределённом прогрессе и не скрывает partial state.
- [ ] Delegation, query и UI остаются bounded и не расширяют grants.
