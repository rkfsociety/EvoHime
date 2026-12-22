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
