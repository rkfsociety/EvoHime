# Память проекта EvoHime

Это краткий индекс подтверждённых неочевидных сведений для будущих задач.
Источником истины остаются исходники, тесты и документы проекта.

- Android `android-latest` — изменяемый указатель. Для привязки APK к коммиту
  используй подтверждение происхождения GitHub Actions и `source_commit` в
  новых метаданных. Ограничения проверки старых APK описаны в
  [аудите Play Protect](../docs/audit-android-play-protect-2026-12-21.md).

## Runtime и владение

- `evohime-core` владеет runtime-состоянием и SQLite; Electron renderer не
  должен получать это состояние напрямую. Подробный контракт находится в
  [`docs/architecture.md`](../docs/architecture.md).
- `Arc::clone` увеличивает счётчик ссылок и сам по себе не копирует объект.
  В Core его нельзя механически заменять на `Arc::as_ref()`: async-задачи,
  `tokio::spawn` и передача владения между обработчиками требуют собственного
  `Arc`. Устранять следует подтверждённые копии содержимого (`String`, `Vec`,
  крупные структуры), сохраняя границы владения и время жизни lock guard.

## Рабочий процесс

- Подтверждённое текущее состояние checkout и release evidence хранятся в
  [`docs/current-state.md`](../docs/current-state.md) и
  [`docs/release-evidence.md`](../docs/release-evidence.md); не копируй их
  таблицы сюда.
- Для очистки сгенерированных игнорируемых артефактов, если автоматическая
  проверка блокирует `rm -rf`, сначала проверь точный путь командой
  `git clean -ndX -- <path>`, затем удали только показанные игнорируемые файлы
  командой `git clean -fdX -- <path>`. Флаг `-X` ограничивает очистку
  игнорируемыми файлами; продолжай только если dry-run перечисляет ожидаемый
  build output. Этот способ проверен на `desktop/evohime-electron/out`.

## Модульная поставка и сервисы

- Канонический реестр всех 26 модулей продукта находится в
  [`modules.manifest.json`](../modules.manifest.json); скрипт
  `scripts/publish-compatible-manifest.ps1` читает список модулей из него,
  а `scripts/check-modules-manifest.ps1` проверяет соответствие версий и
  workflow-файлов.
- Декларативный пакет `core-assets` (`core-assets.zip`) распаковывается
  `evohime-update-agent` в `assets/core-assets` (отдельно от
  `UpdateTransaction::SELECTABLE_COMPONENTS`), а сервисы с
  `restart = "service:<id>"` обновляются без закрытия окна приложения.

- Для анализа автономности сопоставляй `task.efficiency`,
  `task.delivery_result` и Android-диагностику `task_metric_*`.
  Реальная экономия требует повторного замера по одинаковому поручению и
  провайдеру. Контракт описан в [аудите](../docs/audit-eva-self-work.md).

- После сокращения контекста Core передаёт ограниченную проекцию из
  [task_checkpoint](../crates/evohime-core/src/task_checkpoint.rs).
  Локальный кеш чтений проверяет хеш, Android восстанавливает диапазоны
  после проверки аккаунта и HEAD.

- Событие Core `model.request.finished` измеряет полное время вызова.
  TTFT остаётся неизвестным без потокового измерения. Экспорт Android
  использует регистрацию активного поворота и не изменяет состояние задачи.
  См. [контракт](../docs/diagnostic-telemetry.md).

- Стоимость повторного исследования оценивается по доступному usage и новым
  наблюдениям в `recovery::ProgressCost`. Парный сценарий в
  [portable_agent](../crates/evohime-core/src/portable_agent.rs) измеряет байты
  результатов, реальные токены требуют отдельного прогона провайдера.
  Открытые проверки перечислены в [193.2](../docs/plans/193-2-core-agent-coordination-loop-guards-and-session-recall.md).
