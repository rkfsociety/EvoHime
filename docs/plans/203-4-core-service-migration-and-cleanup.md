# План 203.4 — Волна 4: `model-router`, инструментальные сервисы, очистка `Cargo.toml` ядра и закрытие

## Цель этапа
Завершить перенос оставшихся маршрутизирующих и инструментальных модулей, очистить `crates/evohime-core/Cargo.toml` от лишних зависимостей и зафиксировать реальное сокращение времени сборки и тестирования `evohime-core`.

## Состав работ
1. **`model-router` → `crates/evohime-model-router` (`evohime-model-router.exe`):**
   - Перенос `local_model_adaptation.rs` (81.7 KB), `local_model_runtime_manager.rs`, `local_model_compatibility_gateway.rs`, `local_model_performance_calibration.rs`, `local_inference_scheduler.rs`, `free_access_probe.rs`, `free_provider_reliability_routing.rs` (93.9 KB), `free_provider_reliability_routing_tests.rs`.
   - Переключение `core_coordinator_routing.rs` и `ipc_bridge_local_model_adaptation_scheduler.rs` на `ModuleRegistry` (с учётом бюджета IPC-латентности на шаг диалога; быстрая таблица маршрутизации остаётся в `model-gateway`).
### Статус реализации (2026-12-01, частичный)
- `model_resilience_policy` перенесён в `evohime-model-router` (переходный реэкспорт в ядре).
- `free_provider_reliability_routing` и `free_access_probe` перенесены в `evohime-model-router`; связка с журналом ядра оформлена портом `EvidenceJournal` (`database()` + `route_tokens_since()`), реализуемым `EventJournal` в ядре; journal-bound интеграционные тесты остались в ядре через фасад. `task_memory::now_millis` заменён локальным хелпером, `hive_state::quota_window_start_ms` — прямым вызовом `evohime-hive-contract`.
- `local_model_adaptation`, `local_model_runtime_manager`, `local_model_performance_calibration` — следующий срез (нужны порт supervisor-команды и параметр каталога данных).

2. **`model-adapters`, `tools-workspace`, `tools-exec`:**
   - Финальная передача `legacy_parser.rs` (и смежных адаптеров парсинга вызовов) в `evohime-model-adapters`, файловых/git операций в `evohime-tools-workspace`, shell/process операций в `evohime-tools-exec` с проксированием из `tool-runtime` / `evohime-core` через `ModuleRegistry` с проверкой `permissions` в ядре.
3. **Зачистка `crates/evohime-core/Cargo.toml` и `.github/workflows/core.yml`:**
   - Удаление неиспользуемых зависимостей (Win32 GUI, парсеры/HTTP/инструментальные крейты, переехавшие в сервисы) из `crates/evohime-core/Cargo.toml`.
   - Проверка, что `core.yml` тестирует только микроядро и его базовые контракты без пересборки прикладных сервисов.
4. **Финальная верификация и закрытие Планов 202 и 203:**
   - Сравнительный замер времени `core.yml` (до и после очистки) и времени сборки изолированных сервисов в GitHub Actions.
   - Проверка `cargo doc` gates, `rustfmt`, `clippy`, `documentation.tests.ps1`, `check-modules-manifest.ps1`, `compatible-manifest.yml`.
   - Обновление `docs/architecture.md`, `docs/current-state.md`, `docs/release-evidence.md` и удаление временных файлов `203-*` после полного подтверждения в CI.

## Критерии готовности
- [ ] `crates/evohime-core/src` содержит только микроядро (IPC, SQLite/journal, permissions/guardrails, главный цикл агента, `ModuleRegistry`).
- [ ] Прямые вызовы вынесенных доменов в `evohime-core` полностью переведены на `ModuleRegistry`.
- [ ] Лишние зависимости удалены из `crates/evohime-core/Cargo.toml`.
- [ ] Все 26 модулей и `Rust documentation` в CI зелёные, ускорение `core.yml` зафиксировано в `docs/release-evidence.md`.

### CI-срез 24.12.2026

Базовый замер Core 914: workflow 12:09, сборка релиза 7:25,
компиляция unit 3:11 и выполнение 6:59 (1285 тестов прошли).
Кэш релиза совпал, но 17 локальных библиотек всё равно пересобраны.
Сохраняем неизменные локальные зависимости, всегда пересобираем Core,
компилируем unit harness один раз и проверяем две непересекающиеся группы
по полному списку тестов. Все прежние обязательные проверки сохраняются.
CI-only валидация не публикует новый модуль. Замеры холодного/тёплого запуска
и аудит оставшихся зависимостей продолжаются; критерии плана не закрыты.


### Срез Model Router 24.12.2026 (тесты CI пройдены, план частичный)

- Метаданные локального runtime, проверки совместимости и калибровка перенесены в существующий `evohime-model-router`. Core сохраняет обнаружение оборудования, защищённые файловые/сетевые операции, журнал и запуск supervisor. Переходные реэкспорты нужны в том числе для встроенного Android.
- Решения `fit`, `calibration_admit`, `calibration_inspect` проходят через `ModuleRegistry` и разрешение `model.read`, с проверкой результата. При отсутствии готового сервиса возвращается явная ошибка. Исправлена потеря полей hardware и stream_adapter_available при десериализации IPC. Измерения не создаются без фактических данных.
- Тесты исходных чистых контрактов перенесены вместе с кодом; тесты защищённых файловых операций остаются в Core. Добавлены проверки service handler, embedded registry, недоступного сервиса и отказа в разрешении.
- Не завершены: адаптация (переходы, сохранение транзакций и supervisor), фактическая передача файловых и shell-операций с сохранением полномочий, сокращение обязательных зависимостей Core. Не удаляем используемые библиотеки ради формального выполнения плана.

Тёплый CI-контроль на неизменных исходниках: 11:11 против 12:09 базового
прогона, 1285/1285 тестов. Выполнение двух групп 163.86 и 201.74 с,
сокращение критического пути unit-тестов на 51.7%. Несмотря на точное
совпадение кэша релиза, повторно компилировались все 18 локальных crates;
релизная компиляция 9:56 против прежних 7:25. Ускорение релизной сборки
не подтверждено; требуется выяснить причину повторной компиляции.

Проверки исходников коммита 28a33d4ee9a647f36b9ec5886e5da0470c677bf1: Core [51598808651](https://github.com/rkfsociety/EvoHime/actions/runs/51598808651) — 1277/1277 unit-тестов (155+1122), lint, integration, support и Linux успешно; Model Router [51598813169](https://github.com/rkfsociety/EvoHime/actions/runs/51598813169) — 33 unit-теста и 4 doctest, lint и release успешно. 9 прежних чистых тестов вынесены из Core, добавлен 1 тест Core и 2 теста маршрутизатора. Android build/native tests успешно; версия APK не повышалась, неизменная опубликованная версия сохранена. Холодная релизная сборка Core 15:24 после изменения источников зависимости и нового ключа кэша; ускорение не доказано.


### Проверка профиля кэша 25.12.2026

В release job Core 921 [159943510024](https://github.com/rkfsociety/EvoHime/actions/runs/51738445348/job/159943510024) точный кэш восстановил 17/18 локальных библиотек. До и после команды `cargo clean -p evohime-core` в release оставались 3 fingerprints и 2 библиотеки Core; Cargo сообщил об удалении 0 файлов и после сборки повторил эту очистку без удаления. Все 17 зависимостей всё равно компилировались, release занял 5:26. Unit build [159943510060](https://github.com/rkfsociety/EvoHime/actions/runs/51738445348/job/159943510060) показал 18/18 библиотек в кэше, 2:36 компиляции и 1291 тест в двух группах; после сборки очищено 359.4 MiB. Это фактические замеры, а не доказательство ускорения от нового исправления.

CI-helper выбирает явный профиль для каждой очистки (release или dev/debug) и проверяет отсутствие выбранных локальных библиотек и Core EXE после очистки. Частичное попадание очищает все локальные зависимости в нужном профиле, точное — только Core. Синтетические регрессии проверяют аргументы и остатки в обоих Cargo layout. Включён verbose Cargo output для различения `Dirty` и `Fresh`. Не меняются тесты, версия модуля, source mtimes или правила публикации. Эффект проверяется следующим CI-only прогоном, затем повтором с точным кэшем; причину повторной компиляции зависимостей пока не считаем доказанной.
