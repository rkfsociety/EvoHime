# План 209.3 — Typed projection и визуализация Улья

## Цель

Показывать состояние Codex sessions рядом с соответствующими агентами в
существующих сцене Улья и OperationsPanel без второго UI state owner.

## Проекция

- Core объединяет durable assignment/checkpoint state и bounded live lifecycle
  events в `HiveActiveAgent`/Hive snapshot.
- В проекцию входят backend, display model, короткий безопасный session label,
  status, current activity, started/last-updated time, bounded message/action
  counters и terminal reason. Raw prompt, transcript, command payload, output,
  token и credential не входят.
- Snapshot поддерживает active/terminal/recovery states и отделяет «данных нет»
  от нулевых счётчиков или успешного завершения.
- При reconnect UI пересобирается из Core snapshot + event cursor, а не из
  временного renderer cache как источника истины.

## UI

- В настройках Улья добавить выбор `Model Gateway` / `Codex CLI`, состояние
  установки/входа и выбранную опубликованную Codex-модель; недоступность
  объяснять, кнопку выбора не маскировать тихим переходом.
- В карте и списке агентов показывать backend/model badge и короткое состояние
  сессии для каждого agent ID; одинаковые роли остаются раздельными.
- В OperationsPanel дать agent-session inspector: thread label, модель, runtime
  state, elapsed time, текущий typed action, число сообщений/действий,
  завершившую сессию причину и доступное recovery состояние.
- События сообщений/действий отображать через существующий bounded timeline;
  renderer не подключается к app-server напрямую и не читает Codex rollout.
- Добавить i18n строки, loading/empty/error/reconnect и narrow-window states.

## Вероятные точки изменения

- `crates/evohime-hive-contract/src/state.rs` и Core snapshot projection;
- desktop IPC generated/typed mappings и `desktop/evohime-electron/src/shared/api.ts`;
- `OperationsPanel.tsx`, Hive scene/agent inspector, provider settings,
  `i18n.ts` и их существующие тесты.

## Проверки

- Snapshot serialization остаётся совместимым с отсутствующими новыми полями.
- Renderer связывает события по стабильному `child_task_id`, а не по роли,
  времени или порядку доставки.
- Два параллельных implementer/researcher видны с разными session labels и
  независимыми timeline/status.
- При reconnect active/completed/failed/recovery_required состояния сходятся с
  Core snapshot; duplicate events не удваивают counters.
- UI не показывает raw JSONL, prompt, командные аргументы или сведения о входе.

## Recovery и rollback

Старый клиент игнорирует additive поля, новый клиент поддерживает snapshots
без Codex session projection. При ошибке projection UI показывает unavailable
или последнее подтверждённое состояние без выдуманного success. Откат UI
выключает выбор Codex, но сохранённое Core session state остаётся читаемым.

## Gate этапа

- [ ] Session projection типизирована и redacted до IPC.
- [ ] Идентичность, activity и terminal reason отображаются на правильном агенте.
- [ ] Полный runtime transcript и файловый Codex storage не доступны renderer.

## Зависимости

Блокирующие: этапы 1–2 и существующие Hive snapshot/event cursor contracts.
Опционально: отдельное окно полного transcript; оно не является частью первого
релиза без отдельного privacy/retention контракта.

Кандидат Windows UI: исполнитель, модель и effort в настройках Улья отдельно от API-профилей, фактическое подтверждение Core, отдельно наблюдаемые лимиты и неизвестность, статус сессии из долговечной записи назначения. В списке проектов только названия; число недавних неудачных заданий перенесено в сводку. Тесты интерфейса подготовлены, CI и живой запуск ещё не подтверждены.
