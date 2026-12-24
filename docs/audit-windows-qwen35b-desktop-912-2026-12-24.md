# Windows desktop test — Core 912 / Computer Use 0.0.14 (2026-12-24)

## Observed / Наблюдение

The installed Core and Computer Use binaries matched the published SHA-256
values. A new task with Qwen 4 35B completed with budget_exhausted, 78.121 s,
8 model requests with usage, 7 tool calls, 157753 input and 1610 output tokens
(159363 total); 92160 confirmed cached tokens in 5/8 responses. Route default;
provider and cost unknown. The requested file was independently absent.

The model listed and opened the named editor before taking a window snapshot.
The launch PID and actual window PID differed. A complete post-launch window
list and inspection showed one focused writable Document, but neither a
pre-launch baseline nor verified activation existed. Core refused activation
and full-text input before dispatch; no Save As was attempted. Final guard
required_mutation_idle, iteration 7/32, action_idle=6, preparation credits=1.
This is not evidence that the new native multiline input or save route failed:
neither reached dispatch.

## Source and regression coverage — Core 913

The previous instructions required a baseline, but the launch guard did not
enforce it. Once app_open succeeded, the preparation tracker could no longer
take a pre-launch baseline, so it could not establish a new editor target.
Core 913 requires a complete baseline before the exact GUI-only document
launch, credits that evidence at most once in the existing ledger, and returns
an actionable pre-dispatch refusal if it is missing. The duplicate signature
distinguishes the rejected launch from its first corrected attempt. The model
guidance specifies baseline, launch, fresh window list, activation, refresh,
focused Document, then the existing bounded input/save/readback sequence.
An already existing window cannot satisfy the new-window test. No permission,
dispatch, file verification or absolute/idle cap is loosened. The regression
fixture exercises omitted and truncated baselines, one corrected launch,
old-window refusal and the full exact document sequence. CI and device replay
remain required; this change does not establish physical acceptance.

## Кратко

Core 912: запуск до исходного списка окон заблокировал позднее подтверждение
новой цели. Активация и ввод не отправлялись, файла нет. Core 913 требует
полный список до запуска и разрешает один исправленный запрос после отказа
до отправки действия; защита старого окна, прав и результата сохраняется.
Проверить реальную работу после CI. Проблемы #176/#177 остаются открытыми.
