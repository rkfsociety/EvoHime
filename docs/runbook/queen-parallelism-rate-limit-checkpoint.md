# Checkpoint: параллельность Королевы и cooldown провайдера

Дата: 2026-12-14

## Цель

Продолжить работу над двумя проблемами:

1. Повысить полезную параллельность независимых Hive-задач, разрешив контролируемые параллельные исправления разными implementer-агентами.
2. При временном rate limit ждать cooldown и затем продолжать вызовы; использовать `Retry-After` без сокращения до локального короткого backoff и fallback 8 секунд.

## Git-состояние на момент остановки

- Рабочая ветка: `main`.
- Исходный HEAD до обновления: `3a86085e` (`fix(core): support regex search without ripgrep`).
- `origin/main` обновлён через `git fetch origin main` до `ba0536b3` (`Add colored per-chat approval mode to Android composer`), поверх `0e5fb4dd`.
- Локальный коммит `3a86085e` безопасно перенесён rebase на `origin/main`; его новый hash — `083ff128`. Текущая ветка `main` опережает `origin/main` на один коммит, а код задачи пока находится в рабочем дереве.
- Android APK запуск #49312540838 завершился `success`; перед push всё равно заново проверить Actions, чтобы исключить новые активные или заблокирующие failure workflows.
- На момент записи checkpoint push ещё не выполнялся. Никаких сборок/тестов не запускалось.

## Незавершённые изменения в рабочем дереве

Изменены файлы:

- `crates/evohime-core/src/core_agent.rs`
- `crates/evohime-core/src/core_agent_context.rs`
- `crates/evohime-core/src/core_agent_execution.rs`
- `crates/evohime-core/src/core_prelude.rs`
- `crates/evohime-core/src/core_tests.rs`
- `crates/evohime-core/src/hive_delegation.rs`
- `crates/model-gateway/src/lib.rs`
- `crates/model-gateway/src/providers/literouter.rs`
- `crates/model-gateway/src/providers/openai_responses.rs`
- `crates/model-gateway/src/rate_limit_signal.rs`
- `crates/model-gateway/src/retry.rs`
- `crates/tool-runtime/src/tools/agent.rs`
- `docs/architecture/hive.md`
- `docs/providers/literouter.md`
- `docs/runbook/queen-parallelism-rate-limit-checkpoint.md`
- `release-versions/core.txt`
- `release-notes/core.md`

Сделано частично:

- Введены отдельные process-local сигналы transient cooldown и quota window.
- LiteRouter и OpenAI Responses должны проверять cooldown перед dispatch; добавлены попытки сохранять provider hint/`Retry-After` и Core retry после временного rate limit.
- Добавлены первые проверки для `Retry-After`, scopes и разных Hive-role sessions.
- Hive batch допускает read-only делегирования или встроенных implementer с непересекающимися `scope`; scope должен реально ограничивать файловые инструменты и отключать shell/Git.
- Обновлены системные инструкции Королевы и документация.

Это незавершённая и не проверенная реализация, не считать её готовой к публикации. При сверке уже были замечены/остаются риски:

1. Повторно проверить согласованность обработки quota и cooldown сигналов в `crates/model-gateway/src/rate_limit_signal.rs`.
2. Пересмотреть `crates/model-gateway/src/providers/literouter.rs`: не должен спать адаптер и Core одновременно; не терять полную подсказку при fallback-моделях; `AllModelsExhausted` должен иметь валидный cooldown; успешный вызов не должен стирать cooldown других моделей/маршрутов.
3. Пересмотреть `crates/model-gateway/src/providers/openai_responses.rs`: он должен публиковать и ожидать cooldown, разбирать quota/transient ответы, корректно учитывать retry и не скрывать квоту под временным rate-limit сообщением.
4. `crates/evohime-core/src/core_agent_context.rs`: Core retry должен корректно продолжаться, различать quota и временный rate limit, соблюдать cancellation и не превращать ожидание cooldown в request timeout. Сейчас `quota_wait` немедленно отдаёт quota exhausted — проверить, требуется ли это в продукте.
5. `crates/evohime-core/src/core_agent_execution.rs`: проверить поток scope до dispatch, включая нормализацию до вычисления file-gate, динамические `tool_search`/`tool_describe`, права `file_delete`, read_many, workspace sandbox/namespace и отсутствие обхода scope через любой альтернативный инструмент.
6. `max_parallel_subagents` / RPM / RPH / RP4H / RPD: проверить формулу effective cap; текущая локальная доработка считает rate budget на месте.
7. Проверить изменённый форматтером/патчем блок `inherited` в `core_agent_execution.rs` и все `ConversationExecutionContext` initializers после добавления `child_scope` (поле имеет `Default`, но struct destructuring должен совпадать).
8. Добавить интеграционные regression tests для ожидания уже поставленных в очередь запросов и Core retry, а не только unit tests helper-ов.
9. Вернуться к текущему рабочему дереву отдельно от checkpoint-коммита: исправить форматирование `core_agent_execution.rs`, убрать не относящееся к задаче изменение `git`-связанных путей, проверить все partial diffs и только потом решать, какие дополнительные исправления включить.

## Правила релиза

Исходники `crates/evohime-core` попадают в модуль `core`. Обновлённый `origin/main` имеет версию `0.0.000739`; локальный коммит `3a86085e` поднял её до `0.0.000740`. Для текущих изменений версия уже поднята до `0.0.000741` в `release-versions/core.txt`, а `release-notes/core.md` обновлён одной секцией `## 0.0.000741`. Проверить, что тег `module-core-v0.0.000741` свободен.

До push обязательно:

- локальный `3a86085e` уже сохранён поверх `origin/main` как `083ff128`;
- закончить/исправить код и проверить итоговый diff;
- выполнить разрешённые проверки `git diff --check`, `pwsh -NoProfile -File .\scripts\check-modules-manifest.ps1` и `pwsh -NoProfile -File .\scripts\pre-push-check.ps1`;
- локальные сборки и тесты запрещены `AGENTS.md`; в отчёте указать, что их не было;
- дождаться отсутствия активных runs, повторно проверить недавние failure workflows и свободный module tag;
- после этих проверок push разрешён постоянным разрешением Романа от 2026-12-14: `GIT_TERMINAL_PROMPT=0 git push origin main`; затем сравнить `git ls-remote origin main` с `git rev-parse HEAD` и дождаться зелёного CI всех вызванных workflows.

## Что сделать первым при продолжении

1. Сверить `git status`, `git log --left-right origin/main...main` и этот checkpoint; `083ff128` содержит сохранённый локальный `3a86085e` поверх обновлённого origin.
2. Версии `core` в текущем WIP уже подняты до `0.0.000741`.
3. Сначала проверить `rate_limit_signal.rs` и всю цепочку cooldown в gateway/Core.
4. Довести scope enforcement до fail-closed поведения и regression tests.
5. Только после некомпилирующих проверок и повторной проверки Actions/tag создавать финальный коммит и push.

## Проверка CI после checkpoint

На `main` в `b187d5cc` checkpoint был отправлен. CI выявил E0689 в OpenAI Responses, расхождение Android Cargo.lock с зависимостью regex и 20 замечаний rustfmt. В восстановительном изменении явно задан тип счётчика попыток `u32`, исправлена передача ссылки на область в рекурсивной проверке read_many, тест инструкции Королевы приведён к действующему тексту, применены замечания rustfmt и добавлена уже присутствующая в Android lock-файле зависимость regex к tool-runtime. Core 0.0.000742 и Android 0.0.54 ожидают подтверждения CI. Остальные риски и критерии выше остаются открытыми; это не доказательство полной готовности параллельной диспетчеризации.
