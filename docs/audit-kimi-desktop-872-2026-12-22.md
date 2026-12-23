# Kimi desktop autonomy audit / Аудит автономности

Date: 2026-12-22. Windows, Core 0.0.000872, LiteRouter, kimi-k2.7-code-cheap:free, maximum reasoning (UI). Sanitized findings from the exported trace; raw trace and device identifiers are not published.

| Metric | Value |
|---|---:|
| Model requests | 7 |
| Input tokens (reported) | 97287 |
| Output tokens (reported) | 6922 |
| Total tokens | 104209 |
| Summed model latency (not wall time) | 176.612 s |
| Tool calls | 10 |
| Failed tool calls | 4 |
| Completed tasks / code changes | 0 |

## Findings / Результаты

- Two goal_create timeouts; retry arguments changed despite instruction to reuse identical arguments. Goal creation/recovery remains unverified.
- Tool loadout decreased from 24 to 21; two grep calls rejected as unavailable. Shell/search recovery was not attempted before finalization.
- At iteration 6 of configured 32, tools were disabled with iteration_limit_final_answer. Core stopped repeated steps without progress; recovery remained unsuccessful.
- task.completed reports budget_exhausted, while export summary reports success:1. Final verification correctly identifies missing deliverables.
- Final estimated context 41233 versus provider-reported input 9440; UI must distinguish these measures and their denominators. No proof of context truncation (truncated=false).
- All seven routing terminal events succeeded; no provider concurrency error observed. Hive execution, parallel queue and wait/resume were not exercised. No model switch observed. Cache aggregate and wall duration unknown.
- Compared with Core 868 (173527 tokens, 15 requests, no changes), this run spent fewer tokens but is not a controlled benchmark; both failed delivery.

## Follow-up / Дальнейшие действия

Investigate goal timeout/idempotency, tool discovery and recovery, premature finalization and terminal status aggregation; distinguish actual and estimated context. Add regression tests and repeat on installed version. Do not mark LiteRouter concurrency or Hive recovery verified from this run.

## Source follow-up / Исправление по исходникам

Core повторно собирал контекст из уже отфильтрованных схем прошлого шага:
временный cooldown мог превратиться в постоянное отсутствие инструмента.
Кроме того, идентификаторы discovery раньше записывались до проверки
роли и разрешённого набора, позволяя им миновать фактический каталог.
Исправлены восстановление исходного набора и проверка текущего каталога;
добавлена конкретная подсказка tool_search.

goal_create выполняет отдельную проверку критериев через выбранный
маршрут модели внутри 15-секундного тайм-аута. Фактический trace не
разделяет задержки этих подзапросов, поэтому точная причина каждого
тайм-аута неизвестна. Теперь обычная многоэтапная задача не требует
постоянной цели. Тайм-аут допускает одну проверку тех же аргументов;
после двух тайм-аутов повторный model review отклоняется, но чтение
ранее сохранённого результата остаётся возможным. Не увеличены
тайм-ауты, число попыток или бюджет модели.

Добавлены source regression tests, CI ещё не подтверждён на момент
записи. Не доказаны завершение реального Kimi прогона, эффективность на
Android, ночная автономность Улья и provider wait/resume. План 193 открыт,
план 208 сохраняет собственные критерии.

## CI follow-up / Подтверждение CI, 2026-12-23

Core 873 source fix is included in [2b2644b](https://github.com/rkfsociety/EvoHime/commit/2b2644b384b35835d6e2ac18fbb4ea1cb1ba1606).
[Core CI 51177980274](https://github.com/rkfsociety/EvoHime/actions/runs/51177980274)
and [compatibility CI 51180346050](https://github.com/rkfsociety/EvoHime/actions/runs/51180346050)
completed successfully; router, Android, Pages and cleanup also passed. This
confirms the source-level regression, not live Kimi recovery. Later GLM runs
are a distinct [audit](audit-glm-desktop-885-2026-12-23.md); both had partial
acceptance and cannot be substituted for a Kimi replay.
