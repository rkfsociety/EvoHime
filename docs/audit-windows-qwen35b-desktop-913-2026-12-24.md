# Windows desktop test — Core 913 / Computer Use 0.0.14 (2026-12-24)

## Observed / Наблюдение

The installed Core binary matched the published SHA-256. Qwen 4 35B completed
the task with budget_exhausted, 90.088 s, 13 model requests with usage, 12 tool
calls, 311411 input and 3002 output tokens (314413 total); 190912 cached tokens
reported in 9/13 responses. Route default; provider and cost unknown.

Core 913 successfully observed the baseline, launched and identified the new
window, activated it, refreshed its identity and inspected a focused writable
Document. The agent omitted the explicitly requested extension twice; Core
rejected both calls before dispatch. The corrected full-text action dispatched
once with the exact filename, but document_text_matches=false. The user
provided a screenshot of the editor showing corrupted content, with an
incomplete first line and a long repetition of a digit on the next line.
No original screenshot, raw text, task identifiers or local paths are published.
This confirms actual entry failure, not merely a false-negative readback; the
exact reason for the input corruption is unproven. No Save As was attempted
and the requested file was independently absent. Final guard required_mutation_idle,
iteration 12/32, action_idle=6, preparation credits=6.

## Source and regression coverage — Core 914 / Computer Use 0.0.15

SendInput receipt means keys were queued, not consumed. Previously the native
service queued each Unicode scalar with no settling delay and checked only
the final whole document after 100 ms. The revised service paces each scalar
and newline, checks every 16-scalar prefix within the same signed operation,
and stops at the first unconfirmed prefix. The paced dispatch/readback has a shared ten-second deadline; no further keys are sent when it expires. A bounded read-only settling
sequence distinguishes mismatched content from unavailable readback and
checks the target foreground/focus before and after each read. A dispatch
receipt reports the number of submitted scalars, input completeness, and a
match status; no content is returned. The Save As path input also waits for
bounded readback; no input is resent. Core gives an exact filename correction
including the extension, retaining its earlier target, permission and
independent file checks. No clipboard access, shell workaround, saving a
mismatched document, guard extension, or repeat dispatch is introduced.

Regression coverage checks Unicode scalar boundaries and the immediate stop
at a mismatched or unavailable prefix, and exact extension scope. The pacing
change addresses a plausible queue-consumption mechanism; physical replay is
required to determine whether it resolves the observed corruption. The
previous window-preparation fix successfully reached input dispatch. Issues
#176/#177 remain open.

## Кратко

Core 913 достиг отправки ввода, но скриншот подтвердил искажённый текст.
Новая версия контролирует скорость и сверяет префиксы до продолжения,
честно различает несовпадение и недоступность чтения; ошибочный документ
не сохраняется. CI и повтор на устройстве необходимы.
