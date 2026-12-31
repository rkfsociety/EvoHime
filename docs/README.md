# Документация EvoHime

Обновлено: 2026-12-25.

Этот каталог описывает EvoHime для Windows и Android, а также headless Core CLI для Linux. Корневой [`README.md`](../README.md) — пользовательское описание продукта и установка; главный источник команд запуска, требований и критериев проверки — [`AGENTS.md`](../AGENTS.md). Информация о доступном установщике и правилах постоянного релиза находится в [`../installer/release-notes.md`](../installer/release-notes.md), а технические release evidence — в [`release-evidence.md`](release-evidence.md).

## Какой документ читать

| Задача | Документ | Назначение |
| --- | --- | --- |
| Понять структуру основного desktop UI | [ui-design.md](ui-design.md) | Навигация, рабочий контекст, composer, панели, адаптивность и доступность |
| Понять границы и процессы | [`architecture.md`](architecture.md) и [`architecture/`](architecture/) | Остов (границы, процессы, IPC, инварианты, карта) и доменные контракты |
| Узнать, что уже сделано | [`current-state.md`](current-state.md) | Подтверждённое состояние checkout |
| Понять ближайший порядок работ | [`development-plan.md`](development-plan.md) | Исполняемый план и критерии готовности |
| Посмотреть долгосрочные направления | [`roadmap.md`](roadmap.md) | Крупные продуктовые этапы без деталей реализации |
| Проверить решения и зависимости | [`decision-register.md`](decision-register.md) | Accepted/open decisions, владельцы и release impact |
| Понять порядок публикации | [release-publication.md](release-publication.md) | Версии, очистка и совместимость обновлений |
| Пакетный CI и release gate | [release-publication.md](release-publication.md) | Ручной batch dispatch, receipt с точным SHA, gates и публикационные условия; действует после merge в main |
| Проверить статус выпуска | [`release-evidence.md`](release-evidence.md) | Технические gates, blockers и rollback evidence |
| Проверить дизайн окна обновления | [`update-window-design.md`](update-window-design.md), [`.project/updater-window-preview.html`](../.project/updater-window-preview.html) | Утверждённая композиция, состояния и визуальный контракт Electron updater |
| Проверить пользовательское self-repair/self-update | [`current-state.md`](current-state.md), [`architecture/shell-ui.md`](architecture/shell-ui.md), [`release-evidence.md`](release-evidence.md) | Ручной repair-run, обязательные provider/model, CI gates, health-check и rollback |
| Разобрать установленную Еву и фоновые циклы Улья | [`runbook/installed-eva-hive-audit-2026-12-06.md`](runbook/installed-eva-hive-audit-2026-12-06.md) | Снимок логов, настроек и рабочих копий установленного клиента на 2026-12-06 |
| Проверить границы безопасности | [`../SECURITY.md`](../SECURITY.md) | Угрозы, доверие, диагностика и релизные проверки |
| Проверить обновления Android | [`android-update-architecture.md`](android-update-architecture.md) | Проверка APK, системное сохранение и ограничения Play Protect |
| Документировать Rust API | [`../AGENTS.md`](../AGENTS.md), [`../.github/workflows/rustdoc.yml`](../.github/workflows/rustdoc.yml) | Предметные `///`-описания, проверка полноты library API и doc-tests workspace |
| Вызывать инструменты без отказов Core | [`agent-tool-playbook.md`](agent-tool-playbook.md) | Канонические аргументы вызовов, причины отклонений, порядок правки файлов и локальные ограничения нагрузки |
| Посмотреть все инструменты агента и их реальный код | [`tools-inventory.md`](tools-inventory.md) | Полная таблица 105 builtin-tools: схемы, валидация, исполнение, ошибки, таймауты, sandbox и ОС |

## Справочные разделы

- [`features/`](features/) — отдельные контракты и описания функций агента:
  - [`extended-reasoning.md`](features/extended-reasoning.md) — extended reasoning в Core и model gateway;
  - [`reflection.md`](features/reflection.md) — reflection loop после tool-вызовов;
  - [`task-dependency-graphs.md`](features/task-dependency-graphs.md) — графы зависимостей задач;
- [`providers/`](providers/) — провайдеры моделей и их настройка;
- [`security/`](security/) — расширенная модель угроз;

## Планы

Планы отдельных направлений живут в каталоге [`plans/`](plans/).
Актуальный список незавершённых и закрытых направлений, порядок этапов,
граф зависимостей и правило нумерации ведутся только в
[`plans/README.md`](plans/README.md). Один файл — один этап
(`NN-M-slug.md`, где `M = 0` — обзор плана), а порядок реализации
задаётся зависимостями. Реализованный план из каталога удаляется: его контракт
переезжает в доменный файл [`architecture/`](architecture/) (один домен — один
файл; новый домен — новый файл); [`architecture.md`](architecture.md) хранит
только границы, процессы, инварианты и карту и меняется лишь при их изменении,
а подтверждённое состояние — в [`current-state.md`](current-state.md). Лимиты:
[`architecture.md`](architecture.md) ≤ 500 строк, каждый доменный файл
`docs/architecture/*.md` ≤ 2000 строк.

Рядом с ними два документа общего цикла:

- [`development-plan.md`](development-plan.md) — исполняемый план текущего цикла;
- [`roadmap.md`](roadmap.md) — долгосрочные направления без деталей реализации.

Новый план создавайте файлом в `plans/`, а не в корне `docs/`. Параллельный статус реализации в планах не дублируется: подтверждённое состояние остаётся в [`current-state.md`](current-state.md).

## Пользовательская модель

На Windows пользователь скачивает `EvoHime-Setup.exe`, устанавливает приложение и запускает один ярлык `EvoHime`. Короткое имя агента — **Ева**. `evohime-core.exe` и `evohime-supervisor.exe` являются скрытыми внутренними компонентами runtime.
Android поставляется отдельным APK; [порядок установки и обновления](android-update-architecture.md) описывает проверку пакета и системное подтверждение. Возможности платформ и ограничения проверяйте по [`current-state.md`](current-state.md), а не по планам.

Для Linux доступен headless Core CLI `eva`: соберите `evohime-cli` и
`evohime-core` через Cargo и запустите `eva doctor` или `eva run`. CLI сам
запускает Core и подключается к нему через защищённый пользовательский Unix
socket. Electron desktop shell и supervisor остаются Windows-компонентами.

## Правило источника истины

Если документы расходятся, приоритет такой: код и тесты → `current-state.md` → `architecture.md` и `docs/architecture/*.md` (доменные файлы имеют ту же силу, что `architecture.md`) → `development-plan.md` → `roadmap.md`. Историю решений и незавершённые варианты не переносите в статус продукта без подтверждения реализацией. Release evidence хранится отдельно от статуса реализации.

## Владельцы информации

| Вопрос | Канонический документ |
| --- | --- |
| Что реально собрано и проверено в checkout | [`current-state.md`](current-state.md) |
| Какой runtime является утверждённой целью | [`architecture.md`](architecture.md) (остов) и [`architecture/`](architecture/) (доменные контракты) |
| В каком порядке выполнять ближайшую работу | [`development-plan.md`](development-plan.md) |
| Долгосрочные направления без пошаговой реализации | [`roadmap.md`](roadmap.md) |
| Security boundaries и release security gates | [`../SECURITY.md`](../SECURITY.md), [`security/`](security/) |
| Evaluation catalog, deterministic runner и smoke-gate contract | [`evaluations.md`](evaluations.md), [`../tests/evals/`](../tests/evals/) |
| Команды сборки, запуска и проверок | [`agent-reference.md`](agent-reference.md), [`../AGENTS.md`](../AGENTS.md) |
| Установить текущий Windows-клиент | [`../installer/release-notes.md`](../installer/release-notes.md) |
| Provider-specific configuration | [`providers/`](providers/) |
| Core crate contracts and implementation notes | [`architecture.md`](architecture.md), [`architecture/`](architecture/) и README конкретного crate, если он существует |

Один факт не должен поддерживаться вручную в нескольких статусных документах:
ссылки на факт допустимы, копирование таблиц состояния — нет.

## Рабочие правила

Для текущей разработки используйте `start-dev.ps1` (нужен PowerShell 7 или новее: в Windows PowerShell 5.1 сборка не работает) и Windows CI. Полный Rust/Electron/package/installer acceptance-прогон является обязательным источником проверки в GitHub Actions; локально запрещены любые компилирующие и тестовые команды (включая узкие прогоны), допустимы только проверки без компиляции — `git diff --check`, чтение кода, линтеры и скрипты проверки текста (правило 4 `AGENTS.md`). Electron shell живёт в `desktop/evohime-electron`; protocol check, typecheck, тесты и real-Core E2E входят в CI. Установщик и пользовательский запуск работают через Electron `EvoHime.exe`; существующий updater имеет recovery entrypoint и bounded self-healing без нового web-runtime.

Electron renderer — встроенный desktop UI, а отдельный сетевой web-runtime не используется. `start-dev.ps1` собирает native package и открывает Electron `EvoHime.exe`; клиент сам запускает единственный скрытый supervisor, а supervisor — Core. Updater поставляется единым самодостаточным модулем: `updater\EvoHimeUpdater.exe`, его `app.asar` и Rust worker со встроенным transaction/recovery engine входят в общий `updater.zip`. `-SkipBuild` допустим только при наличии готового `.evohime-native\windows-x64`.

При изменении архитектуры, runtime-контрактов или статуса реализации обновляйте соответствующий канонический документ и дату состояния. Не дублируйте подробный план в `roadmap.md` и не добавляйте инструкции для отдельного web-продукта.
## Локальное наблюдение

Настройка и ограничения описаны в [локальном наблюдении](local-observation.md).
Диагностика запросов и экспорт Android описаны в
[контракте диагностической телеметрии](diagnostic-telemetry.md).
