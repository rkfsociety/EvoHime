# Справочник агента EvoHime

Этот документ хранит технические справочники, вынесенные из [`../AGENTS.md`](../AGENTS.md), чтобы корневые правила агента оставались компактными и загружались целиком.

## Требования среды

- Windows 10 2004+ или Windows 11, x64;
- PowerShell 7 или новее: скрипты сборки и запуска в Windows PowerShell 5.1 не работают и останавливаются с явной ошибкой;
- Rust MSVC toolchain;
- Node.js 22 LTS — только для разработки Electron shell; в продукт внешний Node.js не входит.

## Команды

> Перед запуском любых компилирующих или тестовых команд проверь правило 4 в [`../AGENTS.md`](../AGENTS.md): локально на машине Романа сборка и тесты запрещены, их выполняет CI после `push`.

```powershell
# Сборка и запуск desktop-приложения
pwsh -File .\start-dev.ps1

# Запуск уже собранного desktop-пакета
pwsh -File .\start-dev.ps1 -SkipBuild

# Сборка только выбранных модулей в Debug (результаты — в .evohime-native\local-modules)
pwsh -NoProfile -File .\scripts\build-module.ps1 -Module hive
pwsh -NoProfile -File .\scripts\build-module.ps1 -Module core,ui-bundle -Configuration Release
pwsh -NoProfile -File .\scripts\build-module.ps1 -Module listener-runtime -ListenerRungs tiny

# Сборка переносимого Windows-пакета
.\scripts\build-windows-native.ps1

# Запуск без терминала (double-click): debug-сборка пакета и старт UI
.\start-agent.cmd

# Разовый прогон одной задачи через консольный режим Core
.\scripts\test-agent.ps1 -Prompt 'проверь репозиторий'

# Ревью плана и правка по нему без UI (ключ берётся тем же DPAPI-путём)
.\scripts\test-agent.ps1 -ListModels
.\scripts\test-agent.ps1 -ReviewPlan docs\plans\181-4-core-sensitive-egress-guardrails.md -Reviewers 'модель-1,модель-2' -Synthesis 'модель-3' -Revise -Out C:\temp\plan.md

# Официальный headless Core-клиент
cargo run -p evohime-cli -- doctor --json
cargo run -p evohime-cli -- run --json 'проверь репозиторий'
cargo run -p evohime-cli -- status <run-id> --json

# Linux: собери CLI вместе с Core, затем запусти eva; Core стартует автоматически
# Настройки провайдера читаются из ~/.config/evohime/provider.env
# (или $XDG_CONFIG_HOME/evohime/provider.env); формат ключа описан в docs/providers/literouter.md
cargo build --locked --release -p evohime-cli -p evohime-core
./target/release/eva doctor --json

# Поставка движка распознавания: whisper.dll, модели лестницы и манифест
# (нужны CMake и MSVC Build Tools; самому продукту CMake не требуется)
pwsh -File .\scripts\build-listener-runtime.ps1
pwsh -File .\scripts\build-listener-runtime.ps1 -Rungs tiny   # быстрый прогон без тяжёлых ступеней

# Smoke-тест упаковки
$pwsh = Join-Path $PSHOME 'pwsh.exe'
& $pwsh -NoProfile -File scripts\native-package.tests.ps1

# Rust Core foundation
cargo test -p evohime-core -p evohime-local-storage -p evohime-desktop-ipc
cargo check -p evohime-supervisor

# Rust public API documentation gates (also run by rustdoc CI)
cargo doc --workspace --no-deps --locked
$env:RUSTDOCFLAGS='-D missing_docs -D rustdoc::broken_intra_doc_links -D rustdoc::invalid_html_tags'; cargo doc --workspace --lib --no-deps --locked
cargo test --workspace --doc --locked

# Electron shell (desktop\evohime-electron)
cd desktop\evohime-electron
npm run bootstrap        # npm ci без lifecycle-скриптов + allow-list installers
npm run check:protocol   # генерируемые IPC-типы совпадают с каноническим proto
npm run typecheck
npm test                 # adapter, security policy, preload, real-Core E2E (skip без Core)
$env:EVOHIME_UPDATE_E2E='1'; npx vitest run tests/e2e/source-update.e2e.test.ts   # реальное обновление: клон, пересборка, подмена пакета (~7 мин)
npm run build; npm run check:bundle   # статические security-проверки production bundles
npm run dev              # dev-запуск оболочки
npm run studio           # dev-стенд сцены Улья в браузере: http://localhost:5178/hive-studio.html
                         # HiveDashboard в тёмной теме Евы. Боковая навигация декоративная, события имитируются.
                         # Проект выбирается в Улье, сценарий — в «Пульте симуляции».
                         # Стенд повторяет импульсы, Ева показывает каждое событие один раз.
                         # «Работа между событиями» оставляет агентов занятыми без импульсов.
                         # В разделе «Визуальная оценка» доступны 1 и 16 агентов, файловые операции,
                         # 240 модулей, полный цикл и повтор после ошибки. Последние два сценария
                         # можно остановить на этапе и листать кнопкой «Следующий этап».
npm run package          # распакованный Windows package в release\win-unpacked

# Карта проекта для сцены Улья по любому репозиторию (детерминированный сканер,
# без демона и LLM; печатает JSON острова в stdout)
cargo run -p evohime-hive --bin evohime-hive-city-map -- <путь-к-репозиторию>
```

Real-Core E2E тесты требуют собранный Core: `cargo build -p evohime-core` (или `--release`); без бинарника они помечаются как пропущенные.

Для текущих desktop-задач используй Electron shell в `desktop/evohime-electron`, Rust crates и Windows packaging scripts. Подробные решения завершённой миграции и активные работы описаны в [`development-plan.md`](development-plan.md). Electron renderer — встроенная часть desktop-приложения. Отдельный сетевой web-runtime и внешний Node.js runtime не являются частью продукта.

Если Rust-сборка останавливается на `prost-build` или другом crate, сначала проверь доступ Cargo к crates.io:

```powershell
Resolve-DnsName index.crates.io
Test-NetConnection index.crates.io -Port 443
```

## IPC

Протокол редактируется в `crates/desktop-ipc/proto/evohime.desktop.proto`. Rust transport и Electron main/preload adapter должны сохранять совместимость major-версии, sequence replay и bounded frame size. Изменение протокола требует обновить обе стороны и IPC regression tests. Генерируемые TypeScript-типы проверяются `npm run check:protocol`.

Команды `workspace.*`, `chat.*`, `provider.*`, `identity.get` и `repository.get` обслуживает main-процесс: это локальное состояние оболочки, а не права. Всё, что доходит до Core, Core проверяет заново.

Подключение к Core аутентифицируется: supervisor выдаёт launch context (`%LOCALAPPDATA%/EvoHime/runtime/session.json`, owner-only DACL) с именем pipe и session secret, Core выдаёт одноразовый nonce, клиент отвечает `HMAC-SHA256(secret, role | client_id | nonce)`. Роли: `shell` (Electron), `listener` и `cli`. Общий known-answer вектор proof продублирован в Rust и Electron тестах — менять его можно только в обеих реализациях сразу.

## Данные и диагностика

В настройках диагностики можно проверить совместимость модулей и увидеть
установленные и доступные версии. Проверка использует общий updater и его
состояние. Ошибка проверки отображается в панели диагностики.

- SQLite и backup: `%LOCALAPPDATA%\EvoHime` или `EVOHIME_DATA_DIR`;
- журнал событий и задач Core хранится в `%LOCALAPPDATA%\EvoHime\events.db`, а настройки Core — отдельно в `%LOCALAPPDATA%\EvoHime\settings.db`. `settings.db` является основным хранилищем снимков настроек и выбора модели для изображений; копия старого формата синхронизируется в `events.db` для совместимости резервных копий и отката;
- поисковый индекс проектов переносится в отдельный `workspace-index-<id>.db` рядом с `events.db`. Перенос начинается после запуска, когда Core не занят; до него используется прежний индекс. При появлении задачи копирование отменяется и повторяется при простое; окончательное переключение завершается без прерывания. Для переноса требуется свободное место. Уплотнение баз выполняется позже при простое;
- новая резервная копия Core содержит журнал и отдельный индекс проектов, включая данные для поиска без исходных файлов. Старая копия с индексом внутри журнала также поддерживается; при восстановлении индекс переносится в отдельный файл;
- структурированные логи Core, supervisor, моделей и аудита: `%LOCALAPPDATA%\EvoHime\logs\<UTC-дата>\` — `core.jsonl`, `supervisor.jsonl`, `model-trace.jsonl`, `audit.jsonl`. При ротации добавляется номер сегмента, например `core.1.jsonl`. Датированные каталоги хранятся 14 дней; плоские `logs\core.jsonl` и `logs\supervisor.jsonl` относятся к прежней раскладке;
- журнал демона Улья: `%LOCALAPPDATA%\EvoHime\logs\hive.jsonl`; журналы оболочки Electron: `shell-main.jsonl` и `shell-updater.jsonl` в корне того же каталога `logs`;
- `core.jsonl` фиксирует переключения `proactive_evolution_enabled` с прежним/новым значением и ролью IPC-клиента; `hive.jsonl` фиксирует значение этого режима при отмене Pulse и при запуске автономной задачи;
- экспорт «Копировать логи Улья» сохраняет исходные UTC-времена событий в ISO 8601 и ставит новые записи первыми; для событий без исходной метки используется время получения оболочкой;
- отказы задач и безопасные коды причин ищи в датированных `audit.jsonl` и `model-trace.jsonl`; `core.jsonl` описывает запуск Core и IPC, `supervisor.jsonl` — процессы и жизненный цикл;
- listener пишет `%LOCALAPPDATA%\EvoHime\logs\listener.jsonl`;
- локальное состояние оболочки: `%LOCALAPPDATA%\EvoHime\shell\` — `workspaces.json`, `chats.json`, `provider.json`, `window-state.json` (положение, размер и развёрнутое состояние окна);
- обновление: `%LOCALAPPDATA%\EvoHime\update.json` (пишет установщик), `source\` — git checkout, `update-staging\` — собранный пакет, `update-state\` — журнал транзакции. В dev-запуске обновление выключено; для отладки есть `EVOHIME_UPDATE_ENABLED`, `EVOHIME_UPDATE_BRANCH`, `EVOHIME_UPDATE_SOURCE_DIR`, `EVOHIME_UPDATE_INSTALL_DIR`;
- экспорт событий — JSONL через `LocalDatabase::export_events_jsonl`.

Миграции SQLite выполняются транзакционно; перед изменением схемы создаётся backup. Секреты не попадают в исходники и логи: ключ провайдера шифруется через Electron `safeStorage` (DPAPI) в `shell\provider.json` и доходит до Core только окружением supervisor; сохранение ключа перезапускает Core. Для локальной разработки используется `.env` рядом с `start-dev.ps1` по allow-list из `.env.example`.

## Документы и планы

- [`README.md`](README.md) — карта документации и правило источника истины;
- [`architecture.md`](architecture.md) — канонический остов архитектуры (границы, процессы, IPC, инварианты, карта); доменные контракты — в [`architecture/`](architecture/);
- [`current-state.md`](current-state.md) — подтверждённое состояние checkout;
- [`development-plan.md`](development-plan.md) — актуальный implementation plan;
- [`roadmap.md`](roadmap.md) — долгосрочные направления без деталей реализации;
- [`features/`](features/), [`providers/`](providers/), [`security/`](security/) — справочные разделы.

Все планы лежат в [`plans/`](plans/); порядок и правило нумерации описаны в [`plans/README.md`](plans/README.md). Один файл — один этап (`NN-M-slug.md`, где `M = 0` — обзор плана), поэтому этап ревьюется и выпускается отдельно. Новый план получает следующий свободный номер и обязан разделить зависимости на блокирующие и опциональные. Блокирующая зависимость от более позднего этапа означает, что номера расставлены неверно. Реализованный план удаляется из каталога: его контракт переезжает в доменный файл `docs/architecture/` (один домен — один файл; новый домен — новый файл); `docs/architecture.md` хранит только границы, процессы, инварианты и карту и меняется лишь при их изменении, а состояние — в `docs/current-state.md`. Лимиты: `docs/architecture.md` ≤ 500 строк, доменный файл `docs/architecture/*.md` ≤ 2000 строк.

Диагностика нескольких устройств: новые JSONL-записи Core, supervisor, audit,
model trace, Hive daemon и Electron получают `device_id` вида `pc-<32 hex>`.
Один ID создаётся локально в `diagnostic-device-id` в корне каталога данных
EvoHime и сохраняется при обновлениях; отдельные каталоги данных получают
разные ID. Не копируйте этот файл на другое устройство. Markdown-экспорт
содержит ID установки и версию Core на момент экспорта, а не утверждение о
версии каждого старого события. Неизвестный ID обозначается `unknown`.
