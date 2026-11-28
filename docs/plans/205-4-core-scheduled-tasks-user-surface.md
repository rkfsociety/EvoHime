# План 205.4 — Верификация, документация, release evidence и закрытие

## Scope

Финальная проверка сквозного пути и перенос контракта в канонические документы:

- сквозной сценарий: создать пресет составной задачи → «Запускать по
  расписанию» → расписание в «Запланировано» → дождаться/форсировать слот
  («Запустить сейчас») → исход в истории → чат автозадачи в левой панели с
  записями запусков → пауза/удаление;
- очистка временных артефактов сборки после локальных узких прогонов
  (`target/` не оставляется без нужды — правило 10).

## Зависимости

- **Blocking:** этапы [205.1](./205-1-core-scheduled-tasks-user-surface.md),
  [205.2](./205-2-core-scheduled-tasks-user-surface.md),
  [205.3](./205-3-core-scheduled-tasks-user-surface.md).
- **Optional:** нет.

## Verification (полный гейт)

- Rust: `cargo test -p evohime-local-storage`, узкие automation-фильтры
  `-p evohime-core`, `cargo fmt --check`, `cargo doc --workspace --lib --no-deps --locked`
  с `-D missing_docs` (новые публичные элементы документированы предметными `///`).
- Electron: `npm run typecheck`, `npm run check:protocol`, точечные `npx vitest run`
  изменённых тестов, `npm test` adapter/security — по масштабу изменений.
- `git diff --check` и итоговый diff перед коммитом/пушем;
  `pwsh -NoProfile -File .\scripts\pre-push-check.ps1` перед пушем (правило 18).
- Согласованность: инвариант «approval-bearing шаблоны не планируются»
  покрыт тестом; typed `unavailable`-состояния UI не подменяются нулями.

## Документация (правило 7)

- `docs/current-state.md` — раздел «Задачи и расписания»: пользовательский путь
  создания расписания, история запусков, чат автозадачи, привязка
  `automationScheduleId` в shell-состоянии.
- `docs/architecture/workflow.md` (или `capabilities.md` — по месту контракта
  автоматизации): контракт авто-definition и события `run_started`/`run_finished`,
  граница «shell владеет чатами, Core — исполнением».
- `docs/release-evidence.md` — проверки поставки этапов.
- `docs/development-plan.md` — строка плана 205 → закрыт (после выполнения
  критериев).

## Release versions (правила 14/16)

- Исходники публикуемых модулей `core` и `ui-bundle` изменены — в том же
  коммите закрывающего этапа поднимаются `release-versions/core.txt` и
  `release-versions/ui-bundle.txt` на `+1` относительно `origin/main` и
  обновляются секции `## <версия>` в `release-notes/core.md` и
  `release-notes/ui-bundle.md` (1–3 пункта на русском, без внутренней
  терминологии; первый пункт ≤ 75 символов).

## Закрытие плана

- Контракт переносится в доменный файл `docs/architecture/` (один домен — один
  файл); plan-файлы `205-*` удаляются из каталога; `docs/plans/README.md`
  обновляется (план исключается из активного каталога).
- Подтверждение: зелёный CI затронутых модулей после пуша, выполненного по
  прямой просьбе Романа (правила 15–16), сравнение `git ls-remote origin main`
  с `HEAD`.

## Rollback

- План не меняет продукт необратимо: откат — возврат коммитов этапов; данные
  (schedules, runs, events, chats) обратно совместимы.
