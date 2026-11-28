# План 205.3 — IPC/UI: создание расписания, история запусков, чат автозадачи в левой панели

## Scope

Пользовательская поверхность в `desktop/evohime-electron` (renderer — только
отображение, вся логика в main/Core):

1. **Создание расписания из пресета (`WorkflowPanel`).** У каждого пресета в
   состоянии `ready` появляется действие «Запускать по расписанию»: выбор
   времени (час/минуты, локальный часовой пояс пользователя отправляется как
   `timezoneMinutes`), значение `missedGraceMs` по умолчанию
   (`DEFAULT_MISSED_GRACE_MS`). Shell-main собирает запрос
   `automation.saveSchedule`: `schedule_id` генерирует shell (uuid),
   `definition_id = auto:<hex(sha256(owner|preset_id|revision))[..16]>` (тот же
   детерминизм, что в Core — Core создаёт definition при первом сохранении),
   `preset_id`/`preset_revision`/`preset_content_hash` из данных пресета,
   `workspace_path` текущего workspace, `owner_scope` = workspace.
   После сохранения панель «Запланировано» обновляется по событию
   `automation.schedules`.
2. **`ScheduledPanel` — управление и история.**
   - Пауза/возобновление — уже есть (`automation.setScheduleEnabled`).
   - Кнопка «Удалить» → `automation.deleteSchedule` (Этап 1) с подтверждением.
   - Кнопка «Запустить сейчас» → `automation.trigger` (IPC существует; для
     preset-расписаний main запускает тот же preset-путь, `trigger_key`/`correlation_id`/`idempotency_key`
     генерируются main, ручной запуск помечается не как timer).
   - **История запусков**: раскрытие расписания показывает последние запуски
     (`automation.listRuns` по `definitionId`, bounded limit 32) и события
     (`automation.listEvents` по `runId`; плюс schedule-события
     `run_started`/`run_finished`/`preset_blocked`/`schedule_missed`/
     `schedule_skipped` из event-потока). Отображение: состояние, время, исход,
     `error_code`, `last_slot`; ожидающие (queued) запуски помечаются как
     «ждёт завершения предыдущего». Ручной запуск при занятой задаче
     (`already_running`) показывает явное сообщение «Задача уже выполняется».
     Ошибки загрузки — typed `unavailable`, без подмены нулями.
3. **Чат автозадачи в левой панели и режим выполнения.**
   - **Выбор режима при создании расписания.** Диалог «Запускать по
     расписанию» (п. 1) содержит выбор «как выполнять задачу»:
     «в отдельном чате на каждый запуск» (по умолчанию) или «в одном общем
     чате». Выбор сохраняется в записи расписания (поле chat-режима в
     `definition_json` авто-definition — Core-сторона данных; UI читает его
     через `automation.listSchedules`/`listRuns` проекцию, renderer не
     хранит состояние).
   - Shell-main подписан на события Core `automation.run_started` /
     `automation.run_finished` (существующий мост событий Core → renderer
     дополняется обработкой в main).
   - **Общий режим:** main находит чат по новой опциональной привязке
     `automationScheduleId` в `ChatRecord` (`chats.json`, поле добавляется
     аддитивно) или создаёт чат (`chat.create` в рамках workspace расписания)
     с заголовком = имени пресета/workflow; привязка сохраняется идемпотентно.
   - **Режим отдельных чатов (по умолчанию):** каждый запуск создаёт новый
     чат с чистым контекстом — контекст предыдущего запуска не передаётся;
     заголовок = «имя пресета · HH:MM ДД.ММ». Новый чат не ищется по
     `automationScheduleId` (переиспользования нет); в `chats.json`
     сохраняются `automationScheduleId` и `automationRunId` для группировки и
     фильтрации в левой панели. Старые чаты запусков не удаляются автоматически.
   - На каждый запуск в чат добавляется запись `ChatMessage { taskId: run_id,
     prompt: "Автозапуск по расписанию HH:MM — <исход>" }` при старте и итоговая
     при завершении; транскрипт чата фильтруется по `taskIds` существующим
     механизмом.
   - `ProjectSidebar` отображает чаты автозадач с маркером, группируя их по
     расписанию; клик по расписанию в `ScheduledPanel` открывает чат
     последнего запуска (общий режим) или список чатов запусков (режим
     отдельных чатов).
   - Чат автозадачи нельзя использовать как ordinary-чат для новых пользовательских
     промптов в MVP: композер в нём скрыт/заменён подсказкой «Это журнал
     автозадачи» (решение фиксируется; пересматривается в отдельной задаче).
4. **i18n.** Все новые строки интерфейса — с переводами в `src/renderer/src/i18n.ts`
   (RU-канон, EN-переводы), тест переводов не падает.

## Зависимости

- **Blocking:** [План 205.1](./205-1-core-scheduled-tasks-user-surface.md),
  [План 205.2](./205-2-core-scheduled-tasks-user-surface.md) (история полна
  только после фиксации исходов).
- **Optional:** [План 194](./194-0-core-background-jobs-control-center.md) —
  детальный Control Center фоновых задач; настоящий этап не дублирует его
  проекцию и не создаёт второй список запусков.

## Изменяемые контракты

- `desktop/evohime-electron/src/renderer/src/WorkflowPanel.tsx` — действие
  расписания у пресета.
- `desktop/evohime-electron/src/renderer/src/ScheduledPanel.tsx` — удаление,
  ручной запуск, история запусков.
- `desktop/evohime-electron/src/shared/api.ts` — `automation.deleteSchedule`
  (allow-list, типы), `ChatRecord.automationScheduleId?`.
- `desktop/evohime-electron/src/main/index.ts`, `shell-bridge.ts` — обработка
  lifecycle-событий, идемпотентное создание чата, генерация `saveSchedule`/
  `trigger` запросов.
- `desktop/evohime-electron/src/renderer/src/App.tsx` / `ProjectSidebar` —
  маркер и открытие чата автозадачи.
- `src/renderer/src/i18n.ts` — новые строки RU/EN.

## Recovery и безопасность

- `chats.json` — shell-состояние: повреждение/отсутствие записи привязки
  обрабатывается созданием нового чата. Идемпотентность: общий режим — по
  `automationScheduleId`; режим отдельных чатов — по `automationRunId`
  (повторная доставка события `run_started` не создаёт дубль чата запуска).
- Renderer не обращается к Core напрямую и не хранит runtime-состояние — только
  IPC через main.
- Payloads событий/чатов не содержат inputs и credentials; UI показывает
  идентификаторы, время и исход.
- Bounded-валидация всех новых IPC-полей в `shell-bridge.ts` сохраняется.

## Verification

- `npx vitest run` точечно: тесты `ScheduledPanel` (создание/удаление/история),
  `WorkflowPanel` (действие расписания у ready-пресета и только у него),
  adapter/аi18n; E2E с реальным Core — по существующей схеме skip без бинарника.
- Тест main-процесса, общий режим: события двух запусков одного расписания →
  один чат, две пары сообщений; повторная доставка события не создаёт дубль.
- Тест main-процесса, режим отдельных чатов: два запуска → два новых чата с
  чистым контекстом; повторная доставка `run_started` того же запуска не
  создаёт второй чат.
- Тест: выбор режима в диалоге создания сохраняется в расписании и виден в UI.
- `npm run typecheck`, `npm run check:protocol`.

## Release evidence

- Зелёные Electron-джобы CI (`typecheck`, `vitest`, `check:bundle`) и core-джобы
  Этапов 1–2; скриншот-доказательство не требуется — состояние фиксируется в
  `docs/current-state.md` на Этапе 4.

## Rollback

- Откат коммита этапа: renderer возвращается к списку+паузе; новое поле
  `chats.json` игнорируется старым кодом аддитивно; авто-чаты, созданные в
  период работы фичи, остаются обычными архивируемыми чатами.
