# Windows desktop test — Core 911 / Computer Use 0.0.13 (2026-12-24)

## Observed / Наблюдение

After the previous release was verified, the installed binaries were independently
matched to the published SHA-256 values. Qwen 4 35B, route default (provider identity
and cost unknown), repeated the GUI-only creation and save check. The task ended
budget_exhausted, 390.066 s, 27 model requests (all reported usage), 28 tool calls,
846,635 input and 8,824 output tokens (855,459 total); cache 191,360 reported in
11/27 responses, zero read-cache hits. The requested file was independently absent.

The bounded UIA sample now recognized a focused writable Document. After ambiguous
English application lookup the localized application launch succeeded; activation
was confirmed. Single-line type and Enter dispatched all three lines, but every
dispatch invalidated the previous observation. Several stale refusals were recovered
with fresh window lists. Dispatch was not evidence that the actual editor text matched.
One snapshot was rejected stale; a later snapshot was prepared for the model. The
agent then attempted clipboard commands and a drag; no Save As action was sent.
The typed guard recorded required_mutation_idle at iteration 26 of max 32,
action_idle=6, desktop_preparation_credits=9, mutation_idle_limit=true,
required_mutation_pending=true, evidence_idle_limit=false. This confirms the
specific final guard for Core 911, not retrospectively for Core 910. No file
write or independent readback was observed in this run.

## Source and regression coverage — Core 912 / Computer Use 0.0.14

The existing signed app-control and UIA paths are extended, not replaced. For the
explicit new-document, no-project GUI task with literal text in a separate
paragraph and one named Desktop .txt basename, the permitted sequence is:
fresh unique new window -> foreground activation -> focused writable Document ->
one bounded Unicode type_document (LF/CRLF, maximum 256 scalars, other controls
denied) -> local UIA comparison -> fresh window -> fixed Save As chord ->
unique new foreground same-process dialog -> exact-window UIA sample -> one
typed full destination with independent focused Edit comparison -> one Enter ->
fresh original window -> verify_document_file. The original process, prompt
literal and exact basename bind these steps. The known Windows Desktop folder
is resolved locally; the existing filesystem permissions are checked explicitly
against the canonical destination in addition to the signed window-control
approval. The service revalidates the signed destination, refuses a pre-existing
file, checks the dialog path before submit, and refuses repeated or uncertain
typing, other dialog actions, clipboard/shell and direct writes in this scoped
flow. No overwrite confirmation is accepted. A changed target, missing UIA
evidence, unavailable read/write permission, nonstandard dialog, ambiguous
filename or mismatched content fails closed. Standard single-line input elsewhere
remains unchanged. The service returns only match booleans and the user-requested
path; actual UIA contents never leave the service.

Independent bounded read-only verification of the signed canonical regular
file rejects reparse points, oversized files, malformed UTF-8 and mismatched
contents. It normalizes CRLF and optional UTF-8 BOM, not added lines. Only this
receipt satisfies GUI file mutation and verification; dispatch and matching
editor text alone do not. Idle/duplicate/absolute caps remain unchanged. Exact
window inspection resolves a PID with multiple windows through fresh app, pid
and window_id; the former PID-only ambiguity refusal remains. Regression cases
cover exact-literal and filename scope, fresh new target and dialog identity,
one-shot typing, mismatched text/destination and no successful publication
without file proof, bounded multiline and file comparison rules. CI and actual
device replay are required; neither this audit nor the code claims live success.

## Кратко

Core 911: причина остановки теперь установлена точно — required_mutation_idle.
Ввод отправлен, но содержимое редактора не доказано, сохранение не начато.
Core 912 / Computer Use 0.0.14: явный узкий сценарий создания нового текстового
файла через GUI, цель и текст берутся из поручения, ввод/путь сверяются локально,
диалог сохранения и разрешения ограничены, успешным считается только совпадение
фактического нового файла. Старые файлы не перезаписываются. Проверки CI и новый
тест на устройстве ещё необходимы; #176/#177 остаются открытыми.
