# Checkpoint: параллельность Королевы и cooldown провайдера

Дата: 2026-12-14

## Цель

Продолжить работу над двумя проблемами:

1. Повысить полезную параллельность независимых Hive-задач, разрешив контролируемые параллельные исправления разными implementer-агентами.
2. При временном rate limit ждать cooldown и затем продолжать вызовы; использовать `Retry-After` без сокращения до локального короткого backoff и fallback 8 секунд.

## Git-состояние на момент остановки

- Рабочая ветка: `main`.
- `origin/main`: `d8b22ac2` (`fix(core): satisfy retry counter clippy lint and bump versions`). Равнозначный локальный коммит `d8adaef7` был создан одновременно и теперь является боковым дубликатом; его core fix совпадает с удалённым, а удалённый коммит дополнительно содержит bump Android `0.0.57` и release notes. Не пытаться повторно push-ить локальную ветку поверх origin; синхронизировать `main` безопасно, сохранив граф коммитов.
- Исходный локальный коммит `3a86085e` сохранён в истории как `083ff128`; задача сохранена коммитом `b187d5cc`, затем появились `fd4ab294`, `008f3f2b`, `acd297f3` и Clippy fix.
- На `d8b22ac2` работают Rust documentation `49334871322`, Android APK `49334871283`, module router `49334871595` и Core module `49335018130`. Android build, native tests и publish уже успешны; остальные запуски нужно дождаться.
- Core `0.0.000745`, Android `0.0.57`; оба bump уже в удалённом коммите. Локально сборки/тесты не запускались и запрещены `AGENTS.md`.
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

Исходники `crates/evohime-core` попадают в модуль `core`. Удалённый `main` уже содержит Core `0.0.000745` и Android `0.0.57` с release notes. Тег `module-core-v0.0.000745` ещё нужно проверить на занятость перед публикацией module release.

До push обязательно:

- локальный `3a86085e` уже сохранён как `083ff128`, задача и исправления опубликованы;
- перед продолжением безопасно согласовать локальную `main` с `origin/main`, сохранив параллельный commit graph;
- выполнить разрешённые проверки `git diff --check`, `pwsh -NoProfile -File .\scripts\check-modules-manifest.ps1` и `pwsh -NoProfile -File .\scripts\pre-push-check.ps1`;
- локальные сборки и тесты запрещены `AGENTS.md`; в отчёте указать, что их не было;
- дождаться отсутствия активных runs, повторно проверить недавние failure workflows и свободный module tag;
- после этих проверок push разрешён постоянным разрешением Романа от 2026-12-14: `GIT_TERMINAL_PROMPT=0 git push origin main`; затем сравнить `git ls-remote origin main` с `git rev-parse HEAD` и дождаться зелёного CI всех вызванных workflows.

## Что сделать первым при продолжении

1. Дождаться завершения CI для `d8b22ac2` и проверить все вызванные дочерние workflows.
2. Безопасно согласовать локальную `main` с `origin/main`; удалённая ветка уже актуальна и push не нужен.
3. Дальше разбирать нерешённые вопросы cooldown/quota и Linux case-sensitive scope enforcement выше; добавлять regression tests вместе с follow-up фиксом и нужным version bump.

## Проверка CI после checkpoint

История CI: `b187d5cc` выявил E0689 в OpenAI Responses, stale Android lockfile и форматирование; последующие коммиты исправили эти проблемы, scopes и retry-хвост. Core run `49331837498` прошёл build/release/tests, но упал на Clippy `manual_is_multiple_of`; исправление опубликовано как `d8b22ac2` вместе с Core/Android version bumps. Android workflow для нового HEAD уже прошёл; Rust docs, module router, Core и downstream результаты ещё проверяются. Открытые вопросы выше остаются нерешёнными: зелёный CI не доказывает полной готовности параллельной диспетчеризации.
