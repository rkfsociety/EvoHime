# Checkpoint: параллельность Королевы и cooldown провайдера

Дата: 2026-12-14

## Цель

Продолжить работу над двумя проблемами:

1. Повысить полезную параллельность независимых Hive-задач, разрешив контролируемые параллельные исправления разными implementer-агентами.
2. При временном rate limit ждать cooldown и затем продолжать вызовы; использовать `Retry-After` без сокращения до локального короткого backoff и fallback 8 секунд.

## Git-состояние на момент остановки

- Рабочая ветка: `main`.
- `HEAD` и `origin/main`: `acd297f3` (`fix(core): align cooldown tests and remove unreachable retry tail`).
- Исходный локальный коммит `3a86085e` сохранён в истории как `083ff128`; задача сохранена коммитом `b187d5cc`, затем появились исправительные коммиты `fd4ab294`, `008f3f2b` и `acd297f3`.
- В рабочем дереве только финальный Clippy-фикс `is_multiple_of`, bump `core` с `0.0.000744` до `0.0.000745`, release note и обновление этого checkpoint.
- Последняя Core CI-проверка `49331837498` прошла build, unit/integration/support tests и release build, но упала только на Clippy `manual_is_multiple_of`; фикс внесён локально. Rust documentation `49331705734` и Android APK `49331705888` завершились успешно.
- Module router `49331705704` завершился ошибкой, потому что запущенный им Core workflow `49331837498` упал на том же Clippy замечании. После push с исправлением должны пройти новые Core и дочерние workflows.
- На машине разработчика сборки/тесты не запускались и запрещены `AGENTS.md`.

## Содержание задачи и текущее состояние

Основной код уже сохранён и опубликован коммитами выше. Незавершённая реализация включает:

- Введены отдельные process-local сигналы transient cooldown и quota window.
- LiteRouter и OpenAI Responses должны проверять cooldown перед dispatch; добавлены попытки сохранять provider hint/`Retry-After` и Core retry после временного rate limit.
- Добавлены первые проверки для `Retry-After`, scopes и разных Hive-role sessions.
- Hive batch допускает read-only делегирования или встроенных implementer с непересекающимися `scope`; scope должен реально ограничивать файловые инструменты и отключать shell/Git.
- Обновлены системные инструкции Королевы и документация.

CI на `acd297f3` успешно собрал и протестировал большую часть реализации, однако продуктовую и security-сверку всё ещё нужно закончить. Остаются риски:

1. В `rate_limit_signal.rs` `clear_rate_limit(model)` одновременно чистит transient cooldown и quota; оценить, не следует ли разделить очистку, чтобы успешный вызов не стирал состояние другого типа.
2. В `literouter.rs` успешный ответ чистит cooldown текущей модели и ключа `*`; проверить, что общий сигнал не снимает независимый cooldown для других моделей/маршрутов. Проверить также fallback-модели и `AllModelsExhausted`.
3. В `openai_responses.rs` transient cooldown передаётся Core только после исчерпания собственных retry; проверить, что это не создаёт двойное ожидание и quota сохраняет отдельную классификацию.
4. В `core_agent_context.rs` ожидание quota сейчас завершается `provider quota exhausted`, а ожидание transient cooldown спит без явной проверки cancellation. Проверить продуктовую семантику quota и отмену ожидания; убедиться, что cooldown не входит в обычный request timeout.
5. Для scopes проверить Linux case-sensitive пути: `normalized_implementer_scope` приводит scope к lowercase, а `apply_hive_child_scope` формирует из него реальные пути. Проверить `read_many`, `file_delete`, dynamic tool lookup, альтернативные имена инструментов и границы workspace.
6. Перепроверить effective parallel cap по RPM/RPH/RP4H/RPD: сейчас расчёт использует `max(1)` для каждого ненулевого cap, что может не соответствовать ожидаемой скорости при очень низких квотах.
7. Нужны регрессионные тесты ожидания уже поставленных в очередь запросов, Core retry/cancellation и scoped file access на путях с заглавными буквами.
8. После завершения текущего Clippy-fix CI проверить все partial diffs перед дальнейшими изменениями; не считать зелёную сборку доказательством полной безопасности scope или корректности cooldown.

## Правила релиза

Исходники `crates/evohime-core` попадают в модуль `core`. На `origin/main` версия `0.0.000744`; локальный Clippy-fix поднял её до `0.0.000745` и обновил единственную секцию `release-notes/core.md`. Проверить свободный тег `module-core-v0.0.000745` перед push.

До push обязательно:

- локальный `3a86085e` уже сохранён поверх обновлённого origin как `083ff128`; задача сохранена на `main`;
- Clippy-fix и bump версии готовы, проверить итоговый diff;
- выполнить разрешённые проверки `git diff --check`, `pwsh -NoProfile -File .\scripts\check-modules-manifest.ps1` и `pwsh -NoProfile -File .\scripts\pre-push-check.ps1`;
- локальные сборки и тесты запрещены `AGENTS.md`; в отчёте указать, что их не было;
- дождаться отсутствия активных runs, повторно проверить недавние failure workflows и свободный module tag;
- после этих проверок push разрешён постоянным разрешением Романа от 2026-12-14: `GIT_TERMINAL_PROMPT=0 git push origin main`; затем сравнить `git ls-remote origin main` с `git rev-parse HEAD` и дождаться зелёного CI всех вызванных workflows.

## Что сделать первым при продолжении

1. Закончить некомпилирующие проверки локального Clippy-fix, проверить тег `module-core-v0.0.000745`, `pre-push-check` и Actions.
2. Закоммитить Clippy-fix, bump `core` и этот handoff в `main`; push разрешён, но только когда нет активных workflow.
3. После push подтвердить удалённый HEAD и дождаться всех вызванных workflow, включая router, module core, stable release и compatibility manifest.
4. Затем вернуться к нерешённым вопросам cooldown/quota и Linux case-sensitive scope enforcement выше; добавлять тесты в том же follow-up.

## Проверка CI после checkpoint

История CI: `b187d5cc` выявил E0689 в OpenAI Responses, stale Android lockfile и форматирование; последующие коммиты исправили эти проблемы, scopes и retry-хвост. CI `acd297f3`: Rust docs и Android APK успешны; Core build/release, tests и integration успешны, единственный отказ — Clippy `manual_is_multiple_of`, локально исправленный. Module router на том же HEAD завершился ошибкой, потому что дочерний Core run упал по Clippy; он должен быть повторён новым push. Открытые вопросы выше остаются нерешёнными: зелёный CI не доказывает полной готовности параллельной диспетчеризации.
