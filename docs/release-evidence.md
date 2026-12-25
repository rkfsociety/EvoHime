# EvoHime — release evidence и rollback matrix

Обновлено: 2026-12-25.

Этот документ описывает evidence для поставки. Artifact bundle должен быть
redacted: допускаются commit, contract/schema versions, test IDs, hashes,
typed outcomes, bounded metrics и recovery state; credentials, raw provider
output, transcripts, absolute paths и PII запрещены.

## Windows recovery 25.12.2026 — updater 173 / installer 79

На `6e61bd6167a4de09bf85985278b28bc67b562a0c` зелёные
[updater](https://github.com/rkfsociety/EvoHime/actions/runs/51747557325),
[compatible manifest](https://github.com/rkfsociety/EvoHime/actions/runs/51748522278),
[installer](https://github.com/rkfsociety/EvoHime/actions/runs/51748731490),
[router](https://github.com/rkfsociety/EvoHime/actions/runs/51747481297),
[Pages](https://github.com/rkfsociety/EvoHime/actions/runs/51747481288),
[Rust documentation](https://github.com/rkfsociety/EvoHime/actions/runs/51747481345) и
[Android APK](https://github.com/rkfsociety/EvoHime/actions/runs/51747481352).
В Windows Rust job — 17+46+1=64 теста, включая фактический
`updater_relaunch_marker_matches_windows_line_contract`. Format/clippy,
release build и installer smoke успешны.

| Артефакт | Размер, байт | SHA-256 |
| --- | ---: | --- |
| [Updater 173 ZIP](https://github.com/rkfsociety/EvoHime/releases/tag/module-updater-v0.0.0173) | 168418084 | `1232495fdcfeb85cbd7bd9f58020992d5803c2d2ecc7e8dc125df09c5ea1f60f` |
| [Installer 79 EXE](https://github.com/rkfsociety/EvoHime/releases/tag/installer-v0.0.000079) | 119039334 | `983e1c2b1ad7e24d254b8f99a7c928c8c11d3ed8d5f8eaccb48e6ee70aba2671` |
| [Compatible 1233](https://github.com/rkfsociety/EvoHime/releases/tag/compatibility-v0.0.1233) | — | `2a441a1fe66277426d05f16a2beddf5144eba7f32f3e84a2da3917d1f0cf678c` (digest релиза) |

ZIP и EXE независимо скачаны и сверены. Metadata EXE указывает installer79,
updater173 и точный SHA сборки; manifest compatibility получен на физическом
Windows и содержит minimum updater 173. Официальный repair 79 прошёл с кодом 0.
В 09:44–09:47 подтверждён реальный переход 0 → 173, исчезновение marker, затем
загрузка всех модулей, Core 921 и UI 510, отвечающее окно, healthy=true,
аутентифицированный IPC и окончательный ready. Manifest содержит 24 модуля,
recovery committed, retry_count=0; пользовательские БД сохранены. Не
запускалась задача с моделью, следующее самообновление 173 → новая версия не
проверено. Локальных сборок и тестов нет; только официальные CI-артефакты и
read-only наблюдение установленной версии.

## Windows release 25.12.2026 — интерфейс, updater, installer

На `fb9700abc219d2b0f8da47805c42bb49b67f2823` завершились
[router](https://github.com/rkfsociety/EvoHime/actions/runs/51742927888),
[UI 510](https://github.com/rkfsociety/EvoHime/actions/runs/51743040264),
[compatible manifest](https://github.com/rkfsociety/EvoHime/actions/runs/51743620884),
[installer 78](https://github.com/rkfsociety/EvoHime/actions/runs/51743826436),
[Pages](https://github.com/rkfsociety/EvoHime/actions/runs/51742927890) и
[Rust documentation](https://github.com/rkfsociety/EvoHime/actions/runs/51742927862);
связанные cache cleanup также успешны. Updater 172 опубликован из предыдущего
SHA `839d3c4b833bec89b5875d2f24e243637fe59ca7` в
[workflow 51741223658](https://github.com/rkfsociety/EvoHime/actions/runs/51741223658).

| Артефакт | Размер, байт | SHA-256 скачанного файла |
| --- | ---: | --- |
| [UI 510 ZIP](https://github.com/rkfsociety/EvoHime/releases/tag/module-ui-bundle-v0.0.0510) | 840018 | `01bd9dcaf54e157d91c3796e35bcb4497a9c441d250ce1c7ffcd1ad8b529d385` |
| [Updater 172 ZIP](https://github.com/rkfsociety/EvoHime/releases/tag/module-updater-v0.0.0172) | 168420878 | `34af2d3b88311cb7e7dd844b0172756a11e76375833051bdde09a7edf5159470` |
| [Installer 78 EXE](https://github.com/rkfsociety/EvoHime/releases/tag/installer-v0.0.000078) | 118998164 | `394b530a499b01efe3fbeddf90574c89e7a0be520394a5c0fcd0432fe7634220` |
| [Совместимый набор 1231](https://github.com/rkfsociety/EvoHime/releases/tag/compatibility-v0.0.1231) | 19573 | `972647c6c1af7b9f95c55228d9aeb682d54882274d5d4fb18a775de9c49d8ad3` |

Installer metadata подтверждает updater 172 и SHA сборки; совместимый
манифест сгенерирован из того же SHA. CI проверил реальную установку и
переустановку с повреждённым манифестом. Визуальный артефакт
`desktop-studio-visual` содержит три сценария Улья и две темы окна обновления;
тёмный и светлый снимки проверены визуально. Это синтетические сценарии без
пользовательских данных, не измерение живых агентов.
Локальных сборок и тестов не запускали; установленная пользовательская
версия не проверялась. Предыдущий отказ CI визуального захвата исправлен в
указанном SHA, без изменения версии или runtime.

## План 184 — Execution Trace Evaluation (закрыт 2026-12-18)

Core 0.0.000810 и Workflow Engine 0.0.20 опубликованы. На SHA
`b1bd3378da7efe0d6955767ed8aea4501b7c6c2f` успешны
[Core](https://github.com/rkfsociety/EvoHime/actions/runs/50370503972),
[Workflow Engine](https://github.com/rkfsociety/EvoHime/actions/runs/50370509697)
и [trace gates](https://github.com/rkfsociety/EvoHime/actions/runs/50370387479).
Релизы [Core](https://github.com/rkfsociety/EvoHime/releases/tag/module-core-v0.0.000810)
и [Workflow Engine](https://github.com/rkfsociety/EvoHime/releases/tag/module-workflow-engine-v0.0.20)
подтверждены. Исправление теста сохранённых проектов Улья на следующем SHA
`d3d30019a1c22cdc3b9d5816b1783c903c96b4a5` прошло
[Hive CI](https://github.com/rkfsociety/EvoHime/actions/runs/50372791006) и
[compatible manifest](https://github.com/rkfsociety/EvoHime/actions/runs/50373393747).

[Trace gate 50374534284](https://github.com/rkfsociety/EvoHime/actions/runs/50374534284)
на `1330e21446e3302f68ab4b38e2c4d5f7efc6e117` сохранил redacted
`benchmark-report.json` и `summary.jsonl`. Static benchmark проверил три
отдельных source attempts `fixture-core-run/fixture-core-attempt-{1,2,3}`.
Для первого trace hash
`sha256:f56f2b6373b2fa013fcb556b9e4e629ec65e9e38aa703ab5a5e067500bf9f8ba`,
contract hash `sha256:5c55fd9ce8ec522cba74813a7ed614edf643a232fc884e9454aca4f27db46e5a`,
report hash `sha256:d616190c08e4e9122425818afd6ef415abd5ed69f947fffa6c678733bc961b8f`.
SHA-256 файла benchmark report
`d59801104ad28ab2c629044ecc4b2dba3c4dc1b0d78b27ca37b38dcb7160cd91`.
Live local-model benchmark с реальной моделью в этом CI не запускался.
Локально выполнены статический просмотр, `git diff --check` и
`pre-push-check.ps1`; сборки и тесты выполнены в CI.

## Plan 205 — Scheduled tasks user surface (реализовано, CI pending)

Добавлены создание расписания из готового invocation preset, pinned snapshot и
Core auto-definition, управление расписанием, удаление с сохранением истории,
runs/events и automation-чаты в Electron shell. Scheduled preset публикует
`automation.run_started`/`automation.run_finished`; renderer не владеет
runtime-state.

Локально выполнены только `git diff --check`, просмотр diff и штатная генерация
protobuf bindings. Rust/Electron сборки и тесты не запускались по правилу 4
`AGENTS.md`; обязательное подтверждение — в CI после push.

## Plan 202 — Микроядерная декомпозиция Core и изолированные модули-сервисы (закрыт 2026-11-27)

- Реализованы три финальных элемента этапов 202.1 и 202.3: HMAC-SHA256
  аутентификация канала ядро↔сервис (`crates/evohime-service-contract/src/auth.rs`,
  гейтинг в `serve_stream`, рукопожатие в `StdioProcessTransport`), точечный
  hot-restart обновляемых сервисов (`terminate_service_processes` в
  `evohime-updater`, вызов из `evohime-update-agent` перед применением
  изолированных обновлений) и отслеживание сервисных процессов в
  `evohime-supervisor` (`service_pool.rs` + тиковый скан stale-бинарников
  с событием `service_hot_restart`).
- Локальные узкие проверки: `cargo test -p evohime-service-contract`
  (15 unit + 1 doctest), `cargo test -p evohime-updater` (43+ новых теста,
  включая kill по имени образа и защитный белый список), `cargo test -p
  evohime-supervisor --locked` (48 lib + 5 интеграционных), `cargo fmt
  --check`, `git diff --check`. Полные сборки и CI — после push.
- Канонический контракт перенесён в [`architecture/core-services.md`](architecture/core-services.md);
  файлы `docs/plans/202-*.md` удалены. Финальная CI-верификация всех 26 модулей
  выполняется при следующем push (перенесена в этап 203.4).

## Plan 198 — Независимые EvaPulse и Hive (закрыт 2026-11-21)

- На `e1e26fed` завершена реализация Core boundary, bounded acceptance/dead-letter
  retention, независимого EvaPulse status projection и UI-развязки Hive.
- Каноническая документация обновлена в `architecture/hive.md` и
  `current-state.md`.
- Первый post-push module gate был красным по двум причинам, обе исправлены в
  checkout:
  - `core module` [44780612139](https://github.com/rkfsociety/EvoHime/actions/runs/44780612139):
    `core_agent::context::provider_error_diagnostic_tests::provider_diagnostics_are_redacted_before_trace_projection`
    падал на `!serialized.contains("sk-testsecret")`. После сужения детектора
    секретов (`MIN_SECRET_BODY_LEN = 12`, коммит `edc742f4`) короткий маркер в
    тесте больше не распознавался как credential и попадал в trace как есть.
    Тест использует реалистично длинное тело токена, поэтому проверка снова
    проверяет redaction, а не детектор.
  - `ui-bundle module` [44780617073](https://github.com/rkfsociety/EvoHime/actions/runs/44780617073):
    `ui_stops_typing_when_pulse_sleeps` ожидал, что переход EvaPulse в
    `sleeping` гасит индикатор «Королева печатает». Этот тест закреплял
    нарушение границы плана 198; он заменён на
    `ui_typing_indicator_does_not_depend_on_pulse_status`, который проверяет
    обратное: незавершённая задача Улья держит индикатор, а `eva_pulse.status`
    независимо показывает сон Pulse.
- Локально подтверждены `cargo test -p evohime-core --lib provider_error_diagnostic`
  (2/2), `cargo test -p evohime-core --lib sensitive_data_guardrails` (13/13),
  `cargo test -p evohime-core --lib eva_pulse` (31/31),
  `cargo clippy --locked -p evohime-core --all-targets -- -D warnings`,
  `cargo fmt --all -- --check`, Electron `check:protocol`, `typecheck` и
  focused `tests/hive-dashboard.test.tsx` (41/41) вместе с
  `tests/provider-form.test.tsx` (25/25).
- Exact-SHA gate на `1246e503a477ed4f64563e04061365f5c07b4ff8` завершился
  `success`: `module router` [44816613030](https://github.com/rkfsociety/EvoHime/actions/runs/44816613030),
  `Rust documentation` [44816611301](https://github.com/rkfsociety/EvoHime/actions/runs/44816611301),
  `core module` [44816699466](https://github.com/rkfsociety/EvoHime/actions/runs/44816699466),
  `ui-bundle module` [44816694888](https://github.com/rkfsociety/EvoHime/actions/runs/44816694888)
  и `compatible release manifest` [44818652954](https://github.com/rkfsociety/EvoHime/actions/runs/44818652954).
  Core jobs `tests and lint`, `release build`, `Linux headless CLI runtime` и
  `stable module release` — все `success`.
- Модули опубликованы: `module-core-v0.0.000504` и
  `module-ui-bundle-v0.0.0225`; compatible manifest
  `generated_from=1246e503a477ed4f64563e04061365f5c07b4ff8` связывает их с
  `shell-host 0.0.000134`, `supervisor 0.0.000048` и остальным комплектом.
- Граница перенесена в `architecture/hive.md` (раздел «Граница владения
  EvaPulse и Улья»), статус — в `current-state.md`; временные plan-файлы 198
  удалены из `docs/plans/`.

## Plan 197 — Изолированные сессии чатов (закрыт 2026-11-20)

- Реализация `SessionBinding`, multi-route `ModelGateway`, per-chat Electron
  state и optional chat worktree вошла в origin/main через `930f93ab`–`be702a60`.
- Первый release attempt на `248a6a55` был красным из-за module/router gates;
  после исправлений baseline `0a853f88` прошёл Core, UI bundle, shell-host, CLI,
  compatible manifest и остальные module release workflows: все перечисленные
  результаты `success`.
- Контракт перенесён в `architecture/model-routing.md` и
  `architecture/shell-ui.md`; временные plan-файлы удалены после подтверждения
  реализации и CI evidence.

Опубликованный code baseline — `cbd5aa6539ff873248a418ceb133e61fcb91417d`,
синхронизированный с `origin/main` на 2026-09-21. Текущий task-local checkout
дополнительно подключает действия композера renderer: выбор файлов текущего
workspace, существующий режим доступа Core и флаг веб-поиска для следующего
запроса; выбранные EventJournal и Workspace RAG read-only запросы также
используют существующий bounded prepared-connection pool. Новых IPC-контрактов,
Core-owned state и runtime authority не добавлено.
Также удалён legacy full-window `UpdateGate`: blocking progress UI остаётся
только в отдельном updater, а shell больше не рисует экран обновления при
запуске. Для этой задачи локально проверены `typecheck`, полный renderer test
suite, `build:shell`, `build:updater` и `check:bundle`. Shell preview успешно
стартовал из свежей сборки, но native screenshot не снят: доступный CUA-сеанс
не умеет привязать окно Electron; GitHub module-router и публикация `ui-bundle`
ещё не запускались, потому что push не выполнялся.
Исторические release markers в этом baseline описывали более ранние версии;
текущие опубликованные module tags проверяются live module router. Патчи Plan
178 и статусы их публикации перечислены ниже отдельно. Исторические разделы
ниже сохраняют прежнее evidence.

## Статус выпуска

Этот файл разделяет локальную проверку и историческое GitHub evidence.
Актуальный статус текущего checkout фиксируется в `current-state.md`; старые
снимки ниже сохраняются только как evidence исходных запусков.
Исторические run ID ниже сохранены как evidence на момент их запуска и не
являются живым статусом.

### Oversized egress payload и bounded tool output (2026-11-17; текущая задача)

- Причина инцидента: чтение `desktop/evohime-electron/src/renderer/src/OperationsPanel.tsx`
  (~64.7 KiB) давало сообщение модели 66.7 KiB. Guardrail проверял сообщение
  одним вызовом с лимитом 64 KiB, отказывал целиком, отказ превращался в
  `sensitive_data_blocked`, а `task.failed` проецировался как generic
  `task_failed`; транскрипт терял `tool.output` из-за
  `conversation.projection_failed`.
- `redact_boundary_text` переведён на чанкованную редакцию по границам строк:
  большой tool output или сообщение сканируются целиком, а не отвергаются по
  размеру. `CoreEvent::ToolOutput` ограничен 32 KiB с явным суффиксом
  `…[tool output truncated; request the rest with a smaller limit or offset]`.
  Причина отказа guardrail сохраняется в `task.failed`
  (`sensitive_data_blocked`, `egress_payload_too_large`,
  `egress_guardrail_unavailable`) и дублируется в model-trace событием
  `model.egress_blocked` без тела сообщения.
- Marker: core `0.0.000450` → `0.0.000451`; других публикуемых модулей
  изменение не касается.
- Локально выполнены `cargo fmt --all --check` и `git diff --check`.
  Rust-компиляция и тесты локально не запускались (правило 4); их подтверждает
  CI после push, а исправление в установленной версии проверяется только после
  публикации модуля и обновления.

### Core-Owned Local Model Adaptation v1 (2026-09-26; текущая задача)

- Реализован Core-owned GGUF adaptation pipeline на фиксированном llama.cpp
  `b10981` Windows x64 CPU asset. Core проверяет точные archive/runtime hashes,
  хранит только job/evidence metadata в schema 178, повторяет resource preflight
  для FIFO retries и требует exact hash/revision evidence плюс Core approval для
  promotion. Weights не хранятся в SQLite.
- Изменённые исходные модули и patch markers: core `0.0.000379` → `0.0.000380`,
  supervisor `0.0.000045` → `0.0.000046`, shell-host `0.0.000108` →
  `0.0.000109`, ui-bundle `0.0.000121` → `0.0.000122`. `desktop-ipc` поставляется
  как dependency Core; installer version не менялась.
- `supervisor` `0.0.000046` опубликован с артефактом и manifest после успешных
  tests/lint/release build на SHA
  `2ab2c850a0f66f63d1738f718e10b072722dd16c`:
  [workflow 36248438065](https://github.com/rkfsociety/EvoHime/actions/runs/36248438065),
  [release](https://github.com/rkfsociety/EvoHime/releases/tag/module-supervisor-v0.0.000046).
- `shell-host` `0.0.000109` и `ui-bundle` `0.0.000122` опубликованы после
  успешных protocol/typecheck/tests/package gates на SHA
  `69175d090ac6999745d86d0c646e5479e24e9132`:
  [shell-host workflow 36246121422](https://github.com/rkfsociety/EvoHime/actions/runs/36246121422),
  [shell-host release](https://github.com/rkfsociety/EvoHime/releases/tag/module-shell-host-v0.0.000109),
  [UI workflow 36246120383](https://github.com/rkfsociety/EvoHime/actions/runs/36246120383),
  [UI release](https://github.com/rkfsociety/EvoHime/releases/tag/module-ui-bundle-v0.0.000122).
- На исходном code SHA `ade24d82c09466910ef6a3d74b4236402490ac8b` Rust
  documentation workflow `36252760145` прошёл; Core lint выявил три warnings,
  исправленные в последующем task-only commit. На финальном SHA
  `279689476a283fac3b9e6beddadd09f97bfee318` Core workflow
  [36254214711](https://github.com/rkfsociety/EvoHime/actions/runs/36254214711)
  прошёл format, tests, lint, release build и artifact upload, затем опубликовал
  Core `0.0.000380` с manifest:
  [release](https://github.com/rkfsociety/EvoHime/releases/tag/module-core-v0.0.000380).
  Module router [36254168454](https://github.com/rkfsociety/EvoHime/actions/runs/36254168454)
  и совместимый манифест [36255965206](https://github.com/rkfsociety/EvoHime/actions/runs/36255965206)
  завершились успешно. Published compatible manifest указывает
  `generated_from=279689476a283fac3b9e6beddadd09f97bfee318` и содержит точные
  версии и хеши всех четырёх модулей.
- Локальные tests/builds/linters не запускались в plan workflow;
  `git diff --check` passed. Installer не пересобирался: его version и
  packaging contract не изменены.

### Rust public API documentation (2026-09-24)

- На commit `36e0b31989ba025ef066da1653271a894d941cd3` Rust documentation
  workflow [run 35929337091](https://github.com/rkfsociety/EvoHime/actions/runs/35929337091)
  завершился `success`: прошли link/stale-reference gate, `cargo doc --workspace
  --no-deps --locked`, strict library API gate с `-D missing_docs` и workspace
  doc-tests.
- Локально пройдены `cargo doc --workspace --no-deps --locked`,
  `cargo doc --workspace --lib --no-deps --locked` с `-D missing_docs`,
  `-D rustdoc::broken_intra_doc_links` и `-D rustdoc::invalid_html_tags`, а
  также `cargo test --workspace --doc --locked`; последний выполнил примеры
  всех workspace crates успешно (один существующий environment-dependent
  пример помечен ignored).
- `pwsh -NoProfile -File scripts/documentation.tests.ps1` завершился `PASS`.
- Изменение Rust doc-комментариев также активировало module router
  [run 35929337023](https://github.com/rkfsociety/EvoHime/actions/runs/35929337023).
  Router и запущенные им module workflows завершились `failure` на workspace
  `cargo fmt --all -- --check`, до тестов, сборок и публикаций. Module releases
  не выполнялись; этот formatter result не отменяет успешный rustdoc workflow.

### Current code baseline and live gates (2026-09-21)

- Для code baseline `cbd5aa6539ff873248a418ceb133e61fcb91417d` module router
  [run 35567850005](https://github.com/rkfsociety/EvoHime/actions/runs/35567850005),
  core module
  [run 35567896714](https://github.com/rkfsociety/EvoHime/actions/runs/35567896714)
  и compatible release manifest
  [run 35570007272](https://github.com/rkfsociety/EvoHime/actions/runs/35570007272)
  завершились `success`. Опубликован текущий Core release
  [`module-core-v0.0.000362`](https://github.com/rkfsociety/EvoHime/releases/tag/module-core-v0.0.000362).

- Локальный `pwsh -NoProfile -File scripts/documentation.tests.ps1` также
  завершился `PASS` для 110 tracked text files; это документационный gate и не
  заменяет platform-specific package acceptance.

### EventJournal pooled read paths (2026-09-23)

- В checkout добавлен bounded pool lease для journal replay/latest/review,
  conversation history paging и выбранных Workspace RAG status/provenance
  reads. RAG evidence/citation ledger mutations остаются на основной connection.
  Основная connection сохраняет единственный write
  ordering; pool имеет предел четыре и инвалидируется после restore.
- Добавлен regression test на replay без ожидания основной connection mutex.
  Локальные tests/builds/linters не запускались в рамках plan workflow;
  `git diff --check` и статический review фиксируются после завершения изменений.
- Exact-commit GitHub CI и публикация Core module — `UNAVAILABLE` до push.
  `release-versions/core.txt` повышен только на patch, `0.0.000368` →
  `0.0.000369`; после push module router должен dispatch-ить `core.yml`.

### Historical CLI modularization batch and live gates (2026-09-21)

- Исходный CLI-batch checkout `45d80345e9f173d78025c76bcd9897a65a7fa271` был синхронизирован
  с `origin/main`; после десяти task-only коммитов CLI marker достиг
  `0.0.000074`. Production CLI protocol/client facade, command model, output
  projection, exit policy, redaction policy и test harnesses разделены на
  отдельные модули с сохранением прежних public re-export paths.
- Локально на Linux подтверждены `cargo test --locked -p evohime-cli` (11/11),
  `cargo test --locked -p evohime-cli-protocol` (6/6),
  `cargo test --locked -p evohime-cli-contract` (4/4), strict clippy для CLI,
  форматирование, `git diff --check` и release binary smoke; дополнительно
  `cargo check --locked --target x86_64-pc-windows-gnu -p evohime-cli` прошёл
  для Windows-only endpoint/output modules.
- Exact-SHA router run [35544539896](https://github.com/rkfsociety/EvoHime/actions/runs/35544539896),
  CLI run [35544572717](https://github.com/rkfsociety/EvoHime/actions/runs/35544572717)
  и compatibility run [35544846665](https://github.com/rkfsociety/EvoHime/actions/runs/35544846665)
  завершились `success`. Linux job выполнил contract tests, strict clippy,
  release build и fail-closed/invalid-invocation/oversized-stdin smoke gates;
  Windows job выполнил tests, clippy, release build и artifact upload.
- Опубликован release
  [`module-cli-v0.0.000074`](https://github.com/rkfsociety/EvoHime/releases/tag/module-cli-v0.0.000074)
  с `eva.exe` и `cli.manifest.json`; compatibility manifest опубликован
  отдельным fixed release после успешного module gate.

### CLI Windows event-output boundary live gates (2026-09-21)

- После ещё десяти task-only коммитов SHA `ea644b96a60e4d9530dad1211f9f2eb669c2ccac`
  содержит отдельный `windows_event_output` для redacted event stream; CLI
  marker достиг `0.0.000084`, protocol envelope metadata и Windows control
  acknowledgements сохранили прежние public paths и schema.
- Exact-SHA router run
  [35545585804](https://github.com/rkfsociety/EvoHime/actions/runs/35545585804),
  CLI run
  [35545674910](https://github.com/rkfsociety/EvoHime/actions/runs/35545674910)
  и compatibility manifest run
  [35545890168](https://github.com/rkfsociety/EvoHime/actions/runs/35545890168)
  завершились `success`; Linux contract, Windows tests/clippy/release build,
  artifact publication и compatibility gate подтверждены.
- Опубликован release
  [`module-cli-v0.0.000084`](https://github.com/rkfsociety/EvoHime/releases/tag/module-cli-v0.0.000084)
  с `eva.exe` и `cli.manifest.json`.

### CLI Windows endpoint boundary (2026-09-21)

- Named-pipe launch-context loading и platform endpoint setup вынесены из
  command orchestration в отдельный `windows_endpoint` module; Linux fail-closed
  behavior и `CoreClient` public facade не изменены.
- CLI marker повышен до `0.0.000075`; Windows target check и Linux CLI tests
  являются обязательными проверками перед следующим module-router push.
- Watch/event cursor filtering и bounded reconnect loop вынесены из command
  dispatch в отдельный `windows_watch` module; sequence replay и five-attempt
  reconnect policy не изменены, marker CLI повышен до `0.0.000076`.
- `run` request validation, task/workflow start и detach projection вынесены в
  отдельный `windows_run` handler; Core command envelopes и CLI exit mapping не
  изменены, marker CLI повышен до `0.0.000077`.
- Status snapshot и cancel command handlers вынесены в отдельный
  `windows_controls` module; task identity, output redaction и exit mapping
  сохранены, marker CLI повышен до `0.0.000078`.
- Platform-neutral protocol session/write code отделён от event frame reading,
  cursor advancement и task snapshot filtering в `read` module; HMAC/framing
  behavior и `CoreClient` facade сохранены, marker CLI повышен до `0.0.000079`.
- Core protocol command builders разделены на `task_commands` и
  `workflow_commands`; envelope fields, idempotency key и public `CoreClient`
  methods сохранены, marker CLI повышен до `0.0.000080`.
- Auth challenge/TTL/nonce validation отделена от Core generation identity и
  fencing в `auth/challenge` и `auth/generation`; handshake и stale-generation
  rejection invariants сохранены, marker CLI повышен до `0.0.000081`.
- Protocol event cursor/replay path отделён от task snapshot response filtering
  в `event_stream` и `snapshot` modules; interleaved-event bound и task identity
  fence сохранены, marker CLI повышен до `0.0.000082`.
- Общий authenticated command envelope metadata helper централизует protocol,
  client/session generation и request-id fields для task/workflow/snapshot
  builders; handshake остаётся отдельным pre-auth path, marker CLI повышен до
  `0.0.000083`.
- Windows event stream redacted output отделён от doctor/run/cancel acknowledgements
  в `windows_event_output`; payload redaction и NDJSON schema сохранены, marker
  CLI повышен до `0.0.000084`.

### Safe filesystem boundary trace and Ollama CLI (2026-09-20)

- Conversation-bound trace обновлён до projection v3: отказ filesystem
  сохраняет только `path_form`, `path_scope` и `path_boundary_reason`; raw path,
  prompt, arguments и tool output не пересекают projection boundary.
- Markdown export добавляет bounded `tool_failures` summary, а terminal CLI
  показывает те же safe boundary tokens в сообщении `task.failed`.
- Реальный `evohime-core --console` прогон с локальной моделью `qwen3:0.6b`
  успешно завершил обычный workspace-анализ; отдельный boundary-прогон
  получил `absolute/outside_workspace/absolute_path_not_allowed`, а проверка
  `logs/audit.jsonl` не нашла raw path.
- Instruction discovery больше не обходит VCS и generated directories
  (`.evohime-native`, `target`, `node_modules` и связанные build/cache roots),
  поэтому служебные ACL не блокируют запуск агента до вызова модели.
- Module versions: `core 0.0.000298`, `ui-bundle 0.0.000101`, `cli 0.0.000065`.
- Локальные проверки: Core targeted tests, Electron `trace-panel.test.tsx`
  (16/16), TypeScript node/web typecheck, release build Core и два Ollama CLI
  прогона.

### Linux CLI contract verification (2026-09-20)

- `eva` остаётся Windows-only companion binary: на Linux production transport
  fail-closed возвращает `CoreUnavailable`, а не пытается открыть неподдержанный
  named pipe или запускать второй Core runtime.
- Для CLI добавлен отдельный Ubuntu workflow: format, tests, strict clippy,
  build, smoke-проверки exit code `7`/`core_unavailable` и exit code
  `2`/`unknown command or option`, а также oversized `--stdin`; Windows CLI
  publication зависит от успешного Linux contract job.
- Локально на Linux прошли `cargo test --locked -p evohime-cli-protocol` (6/6),
  включая duplex-тест HMAC-handshake, sequence cursor и bounded protobuf-кадров
  `StartTask`/`StartWorkflow`/`StopTask`/`GetTaskSnapshot`, а также
  `cargo test --locked -p evohime-cli` (11/11),
  `cargo test --locked -p evohime-cli-contract` (4/4), включая schema/byte
  bounds и control-byte rejection,
  `cargo test --locked -p evohime-desktop-ipc` (32/32) и его strict clippy,
  `cargo test --locked -p evohime-core --test headless_core_cli_contract`
  (2/2) и strict Core clippy,
  `cargo clippy --locked -p evohime-cli-protocol --all-targets -- -D warnings`,
  `cargo clippy --locked -p evohime-cli --all-targets -- -D warnings`,
  `cargo build --locked --release -p evohime-cli` и release binary smoke
  `eva doctor --json`.
- После исправления stale assertions в trace projection локально прошли
  targeted Core tests `conversation_trace_` (7/7); полный Windows Core gate
  для текущего pushed commit остаётся ответственностью GitHub Actions.
- CLI auth challenge теперь отклоняет не только malformed nonce/TTL, но и уже
  истёкший `expires_at_ms`; marker CLI повышен до `0.0.000055`.
- CLI watch/resume теперь принимает только события с точным `event.task_id`
  текущего run и не завершается terminal event соседнего run; marker CLI
  повышен до `0.0.000056`.
- CLI parser переиспользует canonical prompt/workspace/run-id bounds из
  `evohime-cli-contract`, marker CLI повышен до `0.0.000057`.
- Platform-neutral HMAC/framing/command-envelope client вынесен в отдельный
  workspace crate `evohime-cli-protocol`; Windows-only `eva` сохранил только
  endpoint glue и output/parser, а marker поставляемого CLI повышен до
  `0.0.000058`.
- `GetTaskSnapshot` теперь возвращает task-bound envelope, а CLI пропускает
  interleaved `task.snapshot` другого run; Core marker повышен до `0.0.000298`,
  CLI marker — до `0.0.000059`.
- CLI после handshake отклоняет event из другой Core generation до обновления
  sequence cursor; marker CLI повышен до `0.0.000060`.
- Platform-neutral CLI protocol разделён на внутренние модули `auth`, `client`
  и `commands`, сохранив прежний публичный `CoreClient`; marker CLI повышен до
  `0.0.000061`.
- Windows named-pipe endpoint, reconnect loop и CLI event output вынесены из
  binary entrypoint в отдельный `windows_client` module; marker CLI повышен до
  `0.0.000062`.
- CLI library разделён на фасад и внутренние модули `args`/`events`, сохранив
  прежние публичные re-export paths; marker CLI повышен до `0.0.000063`.
- CLI contract crate разделён на `request` и `events`, сохранив корневые
  публичные re-export paths для `eva` и Core; marker CLI повышен до
  `0.0.000064`.
- Protocol test harness вынесен в отдельный `tests` модуль; production-фасад
  `evohime-cli-protocol` теперь содержит только module wiring и публичный
  `CoreClient`, marker CLI повышен до `0.0.000065`.
- CLI command model (`Command`/`ParseError`) вынесена из parser-а в отдельный
  `command` модуль; корневые re-export paths сохранены, marker CLI повышен до
  `0.0.000066`.
- Windows-only CLI orchestration отделена от human/NDJSON output projection в
  `windows_client` и `windows_output`; Linux contract не меняется, а Windows
  target `cargo check` подтверждает сборку, marker CLI повышен до `0.0.000067`.
- Exit-code enum и terminal-event policy вынесены из event serialization в
  отдельный `exit_code` модуль; корневые CLI re-export paths сохранены, marker
  CLI повышен до `0.0.000068`.
- Byte/JSON boundary `redact_payload` отделена от recursive sensitive-key policy
  в `redaction_policy`; redaction depth/secret filtering остаются прежними,
  marker CLI повышен до `0.0.000069`.
- Parser tests вынесены из `args.rs` в отдельный `args_tests` module; parser
  production surface уменьшен без изменения command/error re-export paths,
  marker CLI повышен до `0.0.000070`.
- Event run-filter test вынесен в отдельный `event_tests` module; event
  serialization API не изменён, marker CLI повышен до `0.0.000071`.
- Redaction boundary tests вынесены в отдельный `redaction_tests` module;
  sensitive-key and depth invariants сохранены, marker CLI повышен до
  `0.0.000072`.
- Bounded stdin tests вынесены из `input.rs` в отдельный `input_tests` module;
  exact-bound and oversized-input behavior сохранены, marker CLI повышен до
  `0.0.000073`.
- CLI event data model (`CliEvent`, schema и byte bound) вынесена из emit/run
  filtering в отдельный `event_model` module; public re-export paths сохранены,
  marker CLI повышен до `0.0.000074`.
- Общий `evohime-cli-contract` отделён от полного Core runtime: `cargo tree`
  для CLI больше не содержит `evohime-core`; Core сохраняет совместимый
  `evohime_core::headless_core_cli` re-export.

### Bounded CLI stdin follow-up (2026-09-20)

- `eva run --stdin` теперь читает только остаток разрешённого prompt bound плюс
  один sentinel byte: oversized stdin отклоняется до неограниченного накопления
  в памяти, а итоговый prompt сохраняет общий лимит `128 KiB`.
- Новые unit tests покрывают ровно допустимый размер и отказ на превышение;
  source module `cli` повышен с `0.0.000047` до `0.0.000048`.

### CLI snapshot response ordering follow-up (2026-09-20)

- `GetTaskSnapshot` теперь принимает только точный `task.snapshot` response и
  пропускает не более 128 interleaved push-событий; первый попавший в канал
  progress-кадр больше не трактуется как status response.
- Linux duplex contract тест воспроизводит порядок `task.progress` →
  `task.snapshot`; source module `cli` повышен до `0.0.000049`.

### CLI Core generation fencing follow-up (2026-09-20)

- После handshake CLI принимает `Ready` только с непустым
  `core_instance_id` и ненулевым `session_epoch`; неполная generation identity
  останавливает клиент до отправки команд.
- Добавлен Linux regression test для обоих malformed-вариантов; source module
  `cli` повышен до `0.0.000050`.

### CLI redaction hardening follow-up (2026-09-20)

- Redaction вынесен в отдельный `redaction`-модуль: известные credential,
  authorization и cookie aliases удаляются из CLI projection, а JSON nesting
  ограничен 64 уровнями.
- Добавлены regression tests для credential aliases и depth bound; публичный
  `redact_payload` сохранён, source module `cli` повышен до `0.0.000051`.

### CLI option-value parsing follow-up (2026-09-20)

- `--workspace` и `--workflow` больше не принимают следующий option token как
  значение; missing option values завершаются bounded `InvalidValue`.
- Usage дополнен `--workflow`/`--stdin`, добавлен parser regression test; source
  module `cli` повышен до `0.0.000052`.

### CLI workflow stdin contract follow-up (2026-09-20)

- `--workflow` вместе с `--stdin` теперь отклоняется до чтения stdin и
  handshake: workflow command пока не передаёт prompt/input в Core, поэтому
  комбинация больше не может silently discard пользовательский текст.
- Добавлен parser regression test; source module `cli` повышен до
  `0.0.000053`.

### CLI authentication challenge validation follow-up (2026-09-20)

- До вычисления HMAC CLI проверяет, что `AuthChallenge` содержит hex nonce
  ровно 32 bytes и ненулевой expiry; malformed challenge завершается
  `authentication_failed` без отправки handshake.
- Duplex fixture переведён на production-shaped nonce, добавлен malformed
  challenge regression test; source module `cli` повышен до `0.0.000054`.

### Safe trace export accepts redacted ordinary payloads (2026-09-20)

- Conversation-bound события экспортируются через Core projection v2:
  tool/model/routing/task metadata остаются видимыми, а prompt, arguments,
  tool output, URL и секреты не пересекают projection boundary.
- Markdown trace содержит deterministic summary: sequence range/continuity,
  event counts, task outcome, tool call/telemetry counts и routing statuses;
  `task.failed` остаётся typed projection с `error_code`, `source` и
  `operation`.
- Main bridge принимает только такой безопасный marker assignment и отклоняет
  необработанные URL, prompt и секретные значения до native save dialog.
- Для `ollama.download` trace отдельно сообщает `observed=yes/no` для
  `shell.ollama_download_fallback`; raw URL и shell payload не передаются.
- UI module patch release: `0.0.000094 -> 0.0.000095`.
- Проверки: `tests/trace-panel.test.tsx`, `tests/shell-bridge.test.ts`,
  `tests/ollama-runtime.test.ts`.

Поставка разделена на versioned module releases с тегами
`module-<module>-v<semver>`, `bootstrap` для первоначальной установки и
`installer` для полного восстановления. `bootstrap` содержит маленький
`EvoHime-Setup.exe` и `EvoHime-Setup.json`; бинарники и runtime публикуются
только в собственных релизах модулей. Fixed release
`compatibility` содержит дешёвый `evohime.compatible.json`, который связывает
конкретные module releases в один совместимый комплект и задаёт minimum updater
version.

## Web installer (current checkout)

Текущий контракт использует только release `installer`: это маленький web
installer, который после запуска получает module releases через compatibility.
Отдельного full/offline installer в текущем checkout нет. Следующие строки и
таблицы сохраняют историческое evidence предыдущего bootstrap-контура.

Текущий release contract использует только tag `installer`: он публикует один
маленький web installer для первой установки и восстановления. `windows.yml`
проверяет native package отдельно и не публикует второй установщик.

Следующий абзац сохранён только как историческое описание предыдущего
bootstrap-перехода и не является текущим контрактом.

Изменение добавляет `bootstrap` release с маленьким `EvoHime-Setup.exe` и
`EvoHime-Setup.json`; полный fixed `installer` release остаётся fallback.
Локально PASS: `cargo test --locked -p evohime-updater --lib` — 35/35,
`npm test -- --run tests/module-update-service.test.ts` — 5/5, `npm run
typecheck`, `actionlint` для bootstrap/router/full workflow, bootstrap source и
release contract smoke, module-router smoke, installer release gate и
`git diff --check`. Тяжёлый native package acceptance в этой задаче не
запускался; web installer проверяется отдельным узким workflow.

GitHub Actions для commit `af6d33e9bd405c3cc6b3ee3471a965d1dd5f2596`:

| Gate | Result |
| --- | --- |
| Transaction module | PASS — [run 35218262467](https://github.com/rkfsociety/EvoHime/actions/runs/35218262467) |
| Updater module | PASS — [run 35218260049](https://github.com/rkfsociety/EvoHime/actions/runs/35218260049) |
| Web installer | PASS — [run 35337328847](https://github.com/rkfsociety/EvoHime/actions/runs/35337328847) |
| Module router | PASS — [run 35337266592](https://github.com/rkfsociety/EvoHime/actions/runs/35337266592) |
| Compatibility manifest | PASS — [run 35337548875](https://github.com/rkfsociety/EvoHime/actions/runs/35337548875) |

Единственный release `installer` опубликован как `EvoHime installer 0.0.000049`
и содержит `EvoHime-Setup.exe` (105425356 bytes) и `EvoHime-Setup.json`. Первый router run
`35218039229` для предыдущего commit остановился на некорректно обработанном
ожидаемом HTTP 404 при probe отсутствующего fixed release; follow-up сбрасывает
этот диагностический exit code только после подтверждённого 404.

## Контракт новой поставки

`shell-host` публикуется как полный ZIP `win-unpacked` с обязательными
`EvoHime.exe` и `resources/app.asar`; встроенный transaction engine применяет его как
shell-tree с rollback. Полный Windows workflow передаёт native и Electron
артефакты из проверочных jobs в packaging job, поэтому Cargo и Electron package
не запускаются повторно. Router выпускает bootstrap после различения
подтверждённого HTTP 404 (релиза нет) и прочих ошибок получения manifest.

`updater` публикуется как единый самодостаточный `updater.zip`, содержащий Rust
`evohime-updater.exe` со встроенным transaction engine и самостоятельный Electron package
`updater/EvoHimeUpdater.exe` с `updater/resources/app.asar`. Автоматический
self-update сначала скачивает и проверяет весь архив, затем bootstrap меняет
worker, UI-каталог и архив с rollback; старые клиенты мигрируют с корневого
`EvoHimeUpdater.exe` без пересборки installer.

Публикация `compatibility` запускается после успешного module workflow или
вручную и не пересобирает installer. Уже установленный клиент остаётся
пригодным для работы: при отсутствии component marker updater считает базовые
версии нулевыми, сначала обновляет себя при необходимости, затем применяет
зафиксированный комплект.

## Исторический снимок GitHub workflow — 2026-09-07

| Событие | Результат |
| --- | --- |
| Коммит | `27757e19031f686ac6b31189af28b9f43ff4e115` |
| Router workflow | PASS — [run 34118502159](https://github.com/rkfsociety/EvoHime/actions/runs/34118502159); без изменений модулей не dispatch’ит модульные workflow |
| Updater workflow | PASS — [run 34117650390](https://github.com/rkfsociety/EvoHime/actions/runs/34117650390) |
| Полный ручной workflow | Статус зафиксирован на момент снимка — [run 34034590713](https://github.com/rkfsociety/EvoHime/actions/runs/34034590713) |
| Постоянный installer | [release `installer`](https://github.com/rkfsociety/EvoHime/releases/tag/installer), опубликован 2026-08-14 |
| Module releases | отдельные релизы для shell-host, ui-bundle, core, supervisor, cli, analysis-worker, listener, listener-runtime, transaction, verifier и updater |
| Installer | [release `installer`](https://github.com/rkfsociety/EvoHime/releases/tag/installer), только `EvoHime-Setup.exe` и `EvoHime-Setup.json` |

Эта таблица является историческим снимком и не описывает текущий checkout.
Полный Rust/Electron/package/installer acceptance-прогон остаётся обязательным
источником проверки fallback в GitHub Actions, а bootstrap имеет отдельный
узкий build/smoke gate.

## Историческая локальная проверка до документационной синхронизации

Старый локальный набор был выполнен на коммите `4f7eea76`:

| Проверка | Результат |
| --- | --- |
| `pwsh -NoProfile -File scripts/documentation.tests.ps1` | PASS, 231 tracked text files |
| `cargo test -p evohime-core --lib --quiet` | PASS, 844/844 |
| `cargo test -p evohime-local-storage --lib --quiet` | PASS, 293/293 |
| `cargo test -p evohime-remote` | PASS, 2/2 |
| `cargo fmt --all -- --check` | PASS |
| `git diff --check` | PASS |

Protocol/typecheck, полный Electron regression, package/installer и
`authenticated-core.e2e`/`real-core.e2e`/`source-update.e2e` в этом прогоне не
запускались. Эти результаты не являются свежим evidence и не заменяют полный
Windows package/installer acceptance.

## Историческое evidence завершённых планов

Разделы ниже сохраняют результаты отдельных планов и не должны читаться как
новый общий счётчик тестов текущего checkout. Для актуального состояния
используйте [`current-state.md`](current-state.md).

## Plan 78 — Capability Workbench v1 (2026-09-02)

- Contract: versioned Core-owned descriptor/instance lifecycle, four scopes,
  exclusive/serialized/parallel concurrency, dynamic tool discovery with
  capability recheck, shared-resource availability and typed cancellation.
- Durability/recovery: additive SQLite schema v74 stores instances, safe
  snapshots and resource leases; bounds are 128-byte IDs, 128 tools, 64
  resources, 32 leases/in-flight calls and 256 KiB snapshots. Heartbeat,
  expiry and degraded recovery do not persist OS handles or raw credentials.
- IPC/UI: authenticated additive command 228/event 73 and Electron
  metadata-only Capability Workbench panel; no arbitrary backend, renderer
  state machine, direct DB access or effect execution.
- Checks: focused Core/storage contract tests, cargo fmt/check/clippy,
  protocol generation/check, Electron typecheck, focused panel test and full
  Electron regression. `git diff --check` passed; evidence excludes secrets,
  prompts, raw outputs, handles, absolute paths and PII.

Continuation Policy v1 зафиксирован task-only коммитом `605c5ba1` с последующим
исправлением миграционного порядка и boxed IPC future в текущем task commit:
schema `v36`, authenticated IPC tags `151–156`, Core decision outcomes
`Continue/Complete/PauseForApproval/Blocked/BudgetLimited/StopFailed/StopUser`,
durable idempotency/action dedup, task binding, restart-to-block recovery и
metadata-only typed projection. Regression evidence: fresh-schema continuation
table assertions, 206 local-storage tests, 560 Core tests, 35 desktop-ipc
tests, `cargo fmt --all -- --check`, strict clippy, `npm run check:protocol`,
`npm run typecheck`, continuation panel test и реальный Core E2E (3 tests
passed: handshake, reconnect, workflow template). Prompt, workspace path,
secrets, raw provider output и hidden reasoning не входят в projection.

Последнее evidence для Persistent Goals зафиксировано на task-only коммите
`6d3c1c98` (29 августа 2026 года): `GoalV1`/`GoalStore` v1, SQLite schema
`v33`, canonical SHA-256 hash, immutable revisions/events, Core-minted
user-decision evidence, проверка runtime-ссылок и bounded `projection_truncated`.
Authenticated `desktop-ipc-v1` использует Goal commands tags `142–150` и typed
events oneof `20–22`; клиентские Verify-поля evidence/verifier зарезервированы,
поэтому renderer не может self-attest.

Reproducible gates: `cargo test -p evohime-core -p evohime-local-storage
-p evohime-desktop-ipc` — Core 556, local-storage 204, desktop-ipc 35 passed;
`cargo clippy -p evohime-core -p evohime-local-storage -p evohime-desktop-ipc
--all-targets -- -D warnings`; `cargo fmt --all -- --check`; `cargo check -p
evohime-supervisor`; `npm run check:protocol`; `npm run typecheck`; `npm test
-- --run` — 60 files, 469 passed, 2 skipped; `git diff --check`. Focused
evidence includes `persistent_goal_ipc_is_typed_bounded_and_recoverable`,
`recovery_reports_missing_link_without_retrying_any_effect`, all Goal storage
contract/migration/corruption tests, typed pipe projection and GoalPanel tests.
No credentials, raw provider output, prompts, hidden reasoning, absolute paths
or PII enter the Goal projection/release evidence.

Для повторяемого полного gate используется `scripts/final-release-audit.tests.ps1`:
он включает Rust Core/storage/IPC tests, rustfmt, automation boundary,
backup/restore и redaction gates, Electron protocol и typecheck. Результат
конкретного запуска фиксируется отдельной записью release evidence; старые
результаты ниже не являются текущим общим счётчиком тестов. Compatibility,
native-package, installer и upgrade/rollback gates проходят в Windows CI.
Documentation gate проверяет все tracked text-файлы, относительные Markdown-ссылки
и запрет устаревших удалённых audit-документов.

Code signing не входит в текущий release scope; manifest/hash остаётся
документированным trust root. Optional browser/voice/vision adapters работают
через typed `backend_unavailable` и не расширяют базовый runtime.

## Rollback / disable

| Компонент | До изменения | При crash/ошибке | Disable/cleanup | Evidence |
| --- | --- | --- | --- | --- |
| SQLite schema / automation tables | backup с checksum и schema version | restore safety backup; повторить migration только после проверки | удалить только expired snapshots/archive по retention | `evohime-local-storage` backup tests |
| Automation archive | canonical run/events/snapshots JSON с SHA-256 и сроком retention | transaction restores only after checksum and identity validation | `sweep_expired_archives` удаляет только истёкшие archives | `automation_store` archive/restore test |
| Core/supervisor package | полный install backup и transaction journal | встроенный updater transaction engine откатывает staging и очищает journal | остановить компонент, сохранить redacted diagnostic | `electron-fault` и installer rollback smoke |
| User-triggered self-repair update | isolated checkout, bounded diff/tests, commit SHA, CI state и installer marker | health timeout или failed startup возвращает полный backup | repair остаётся failed/recoverable, без повторного push или restart | Electron repair tests, updater health-marker tests, authenticated Core E2E |
| Optional browser/voice/vision adapter | capability manifest/hash и typed availability | `backend_unavailable`, без Core state mutation | disable adapter, remove staging/runtime cache | `decision-register.md`, adapter contract tests |
| Automation simulation | ephemeral state, fake-provider fixture | discard ephemeral state; no production recovery | delete temp workspace after run | automation A05/A06 fixtures |
| Persistent Goal projection | schema v33 backup, immutable Goal revisions/events and Core-owned evidence | restore the pre-v33 safety backup; corrupt/missing references stay typed error or bounded recovery warning; no blind retry | disable by withholding the additive `goals` capability; old clients remain compatible; retain audit rows per Core policy | Goal storage, recovery, IPC and Electron focused tests |
| Persistent Analysis Kernel (implemented, plan 28 closed 2026-08-30) | schema v38 backup, metadata-only session/object manifest, authenticated Core↔supervisor worker channel, ephemeral runtime state and allowlisted worker identity | reset/stop on limit, crash or recovery; crash fencing clears process memory and forbids blind retry; checkpoint/child refs are immutable and selected | disable by withholding additive `analysis_kernel` capability; preserve manifest/audit metadata; optional artifact/tool surfaces fail closed typed unavailable | release-evidence gate, Core 573, storage 212, supervisor 32+2, real packaged worker manifest and Core/supervisor fault smoke passed; evidence redacted |
| Continual Refinement v1 (implemented, plan 29 closed 2026-08-30) | schema v39 backup, bounded candidate/evidence metadata, immutable revisions, SHA-256 content hash, authenticated IPC 166–168 | optimistic stale transition is typed; unsupported Skill/PromptRule activation is `unavailable`; raw body/transcript/credentials never enter projection | disable additive refinement capability; retain bounded audit metadata; no blind activation retry | Core 578, storage 214, desktop IPC 35, Electron 472 passed/2 skipped, strict clippy, protocol/typecheck and release Core build passed; evidence redacted |

| Visual Workflow Builder v1 (implemented, plan 31 closed 2026-08-30) | additive schema v39, typed graph/layout contract, draft/version/handoff metadata, IPC 173/event 33 | optimistic revision and owner-scoped single-use handoff; publish is atomic and immutable; inspection is read-only | withhold `workflow_builder` capability; retain bounded draft/version metadata; no renderer-side dispatch | Core 583, storage 217, desktop IPC regression passed, Electron focused builder tests 2 passed, protocol/typecheck, strict clippy and Core build passed; hash separation and redaction covered |
| Conversational Workflow Composer v1 (implemented, plan 32 closed 2026-08-30) | strict `composer-request/v1`/`composer-proposal/v1`, shared Builder provenance metadata, IPC 174/event 34 | bounded Core gateway call; proposal validation/binding; typed edit/save/handoff; stale owner/revision/hash rejection; no automatic workflow effect | withhold Composer capability; retain only redacted request/proposal/catalog hashes; model unavailable/invalid remains typed failure | Core/storage checks, stale-handoff storage regression, Electron Composer focused test, 474 Electron tests with 2 штатно skipped, protocol/typecheck/build/bundle passed; evidence redacted |
| Invocation Presets v1 (implemented, plan 35 closed 2026-08-30) | immutable version-pinned revisions, sanitizer/hash contract, automation schedule preset snapshot, authenticated IPC 179–180/event 37 | migration preview/commit is explicit; temporary override is run-only; scheduler checks hash/state and uses ordinary WorkflowRuntime; no raw secrets/prompt/output | disable by withholding `invocation_preset`; retain redacted revisions and blocked drift evidence; unknown outcome never retries blindly | Core 600, storage 222, desktop IPC 35, Electron 478 passed/2 skipped, protocol/typecheck, fmt, clippy and scheduler/migration focused tests; evidence redacted |
| Agent Benchmark Matrix v1 (implemented, plan 36 closed 2026-08-31) | schema v42 metadata-only suites/runs/attempts/baselines, Core contract hash, bounded executor and P50/P95/P99 metrics, authenticated IPC 181–182/event 38 | deterministic executor is offline and reproducible; provider mode is explicit and unavailable without configured environment; unknown/skipped/unavailable never pass; baseline promotion is optimistic and explicit | withhold `benchmark_matrix`; retain redacted run metadata; cancel/disable prevents new attempts; no raw prompt/output, credentials, production data or blind external retry | Core benchmark 5/5, storage 1/1, `cargo eval benchmark --attempts 3` and PowerShell smoke redacted JSON report, protocol/typecheck, focused panel test and Electron 480 passed/2 skipped; evidence redacted |
| Agent Middleware Pipeline v1 (implemented, plan 37 closed 2026-08-31) | schema v43 immutable definition/run snapshots, eight typed phases, deterministic ordering, bounded immutable overrides, authenticated IPC 183–184/event 39 | Core rechecks capability snapshot before effect; duplicate is not replayed; blocked/stale/unknown remain typed non-success; raw prompt/output and executable imported code excluded | withhold `agent_middleware_pipeline`; retain only redacted definition/run metadata; transient hook payloads are discarded; no blind retry after unknown | Core contract/recovery 7/7, storage 1/1, desktop IPC 35/35, protocol/typecheck, focused Electron panel 1/1; evidence redacted |
| Adaptive Tool Catalog v1 (implemented, plan 38 closed 2026-08-31) | derived Core catalog from `ToolRegistry` manifests; default 8/hard 32; deterministic and optional semantic/model id validation; process-local cache key includes revision/registry/policy/grant/query/selector/limit | permission preflight is authoritative; unknown/duplicate model ids fail closed; empty/no-match uses deterministic top-ranked fallback; no legacy schema widening; no new SQLite state | withhold catalog projection by returning no authorized loadout; cache disappears on restart; keep existing `model.context` event and journal diagnostics bounded/redacted | Core 613/613, adaptive focused 4/4, Electron focused 1/1 and full 481/483 (2 source-update skipped), protocol/typecheck, fmt/check and diff-check; evidence redacted |
| Sensitive Data Guardrails v1 (implemented, plan 40 closed 2026-08-31) | Core contract v1, deterministic policy hash, bounded redact/mask/hash/block, recursive JSON, cross-chunk streaming, model/tool/stream/trace admission; ephemeral state and no schema migration | precedence and bounds fail closed; private key block, structured traversal, provider/tool redaction and restart discard are covered; permissions/approval/effect ledger remain authoritative | withhold additive `sensitive_data_guardrails`; existing trace remains metadata-only; no blind retry or external DLP dependency | Core 621/621 + recovery 3/3, local storage 224/224, desktop IPC 36/36, Electron 484/486 (2 source-update skipped), protocol/typecheck, fmt/clippy and diff-check; evidence redacted |
| Execution Policy Profiles v1 (implemented, plan 41 closed 2026-08-31) | versioned shared ToolRegistry resolver for `bash`/`script_execute`, schema v44 catalog, canonical profile hash, bounded timeout/output, deny-by-default environment, Windows Job Object backend, authenticated IPC 187/event 42 | profile/backend cannot be selected by command text; user env is rejected; required backend fails before dispatch; workspace is canonicalized; handles/output/leases are ephemeral; unknown/unavailable are non-success | withhold profile status/projection on invalid or unavailable backend; preserve existing permission/approval/effect ledger; no blind retry after cancellation/unknown; no credentials/raw output in IPC | runtime profile 2/2, storage catalog 1/1, Core/IPC compile, protocol check/typecheck, Electron focused panel 1/1, fmt/check and diff-check; Windows Job Object smoke is required on Windows release agents; evidence redacted |
| Model Resilience Policy v1 (implemented, plan 42 closed 2026-08-31) | Core contract/hash, normalized failure taxonomy, bounded retry/fallback budgets, allowlisted profile compatibility, ephemeral run overlay, authenticated IPC 188/event 43 | profile fallback rechecks capability/privacy/residency; provider payload stays in adapter; cancellation and dispatch unknown are non-success; schema remains v44; no raw prompt/output/credentials in projection | withhold resilience projection on invalid policy; provenance recovery remains authoritative; restart never blind-retries an external effect; existing routing/gateway authority is reused | Core contract 7/7, Core/IPC check, Electron focused panel 1/1, protocol/typecheck; full regression evidence and exact commands recorded at release; evidence redacted |

Rollback не обещает откат уже совершённых внешних side effects: такие effects
идут через existing receipts/reconciliation и требуют typed unknown outcome.

## Evidence format

Каждый bundle содержит `manifest.jsonl` с полями `evidence_version`, `commit`,
`test_id`, `contract_version`, `environment_class`, `expected_outcome`,
`actual_outcome`, `event_sequence`, `artifact_sha256` и `redaction_status`.
Время и абсолютные пути не являются частью replay hash. Retention: CI evidence
1 день, local diagnostic export 7 дней, automation archive 30 дней, а durable
audit хранится по его собственному Core policy.

## Privacy, egress и maintenance

- базовый package не содержит credentials, Python/Node runtime, model assets,
  public HTTP listener или cloud control plane;
- optional adapter manifest содержит только stable ID/version/hash/license и
  typed availability, никогда не ключи и не raw media;
- `scripts/release-evidence.tests.ps1` проверяет обязательные документы,
  запускает focused backup/restore и redaction tests и запрещённые markers;
- license/attribution inventory ведётся в [`licenses/README.md`](licenses/README.md)
  и обновляется в том же коммите, что и новый distributed artifact.
## Plan 39 — Structured Response Contract v1 (2026-08-31)

- Contract: `evohime-model-gateway::structured_response`, schema v1, bounded
  64 KiB schema and 3 total attempts / 2 repair retries.
- Safety: local Core validation; synthetic output tool is non-capability and
  never reaches ToolRegistry; provenance is redacted; restart does not blind
  retry an unfinished provider request; no SQLite migration.
- IPC/UI: additive authenticated command tag 185 and event tag 40;
  Electron metadata-only panel and bridge.
- Fresh checks: model-gateway structured-response unit test, Core lifecycle
  unit test, `npm run check:protocol`, `npm run typecheck`, focused Vitest,
  `cargo fmt --all -- --check`, and `git diff --check`.

## Plan 42 — Model Resilience Policy v1 (2026-08-31)

- Contract/runtime: `cargo test -p evohime-core model_resilience_policy
  --no-fail-fast`; `cargo test -p evohime-core --test
  model_resilience_policy_contract --no-fail-fast` — 7/7.
- Regression: `cargo test -p evohime-core -p evohime-local-storage
  -p evohime-desktop-ipc --no-fail-fast` — Core 626, storage 225, IPC 36.
- Electron: `npm run check:protocol`, `npm run typecheck`, `npm test` — 486
  passed, 2 штатно skipped; `npm run build`; `npm run check:bundle`.
- Safety: schema remains v44; IPC is authenticated additive 188/event 43;
  policy projection is metadata-only and provenance recovery forbids blind retry
  after dispatch unknown outcome.

## Plan 43 — Execution Backend Registry v1 (2026-08-31)

- Contract: `evohime-core::execution_backend_registry`, version 1; bounded
  lowercase backend ids, canonical HTTPS remote endpoints, typed health/failure
  states, Core-policy capability intersection and immutable run snapshot.
- Storage: additive SQLite schema v45 with metadata-only backend/default/event
  tables; credentials are refs only and remote transport is not installed.
- IPC/UI: authenticated additive command 189/event 44; Electron projection is
  metadata-only. Remote handshake is explicitly `transport_unavailable`; no
  automatic failover or blind retry.
- Focused checks: Core 3/3 registry tests, storage 1/1 focused and 226/226
  storage regression, desktop IPC 36/36, Electron focused panel 1/1,
  `npm run check:protocol`, `npm run typecheck`; full Core regression 629 tests
  passed after the schema assertion update. Evidence contains no credentials,
  raw prompts/outputs or absolute paths.

## Plan 44 — Tool Simulation Runtime v1 (2026-08-31)

- Contract: schema v1, explicit Real/Fixture/Emulated/DryRun modes, deterministic
  tool-id plus SHA-256 input fixture matching, bounded input/output, typed
  synthetic/fixture provenance and Structured Response validation.
- Runtime: Core interception occurs after policy recheck and before any
  ToolRegistry effect adapter. Missing/stale/invalid fixtures fail closed;
  simulation never falls back to Real. Workflow fixture path and
  `FixtureToolBenchmarkExecutor` are provider-free and side-effect-free.
- Recovery/storage: idempotent duplicate delivery is stable; run/fixture/policy
  state is ephemeral and restart discards it. SQLite schema remains v45; no
  migration or durable simulation payload is introduced.
- IPC/UI: authenticated additive command 190/event 45; Electron receives only
  bounded mode/state/provenance/count metadata. Raw fixture/input/output,
  prompts, credentials and executable identities are absent; panel warning is
  always visible.
- Evidence: Core contract 2/2, recovery 1/1, workflow interception 1/1,
  fixture benchmark 1/1, Electron panel 1/1, protocol check and typecheck pass;
  full regression and final commands are recorded with the closing commit.

## Plan 45 — External Coding Agent Adapter v1 (2026-08-31)

- Contract: `evohime.external-agent/v1`, bounded newline-delimited frames,
  manifest/capability handshake, immutable agent snapshot, declared credential
  slots and typed unknown/unavailable outcomes.
- Storage/runtime: additive SQLite schema v46 stores metadata-only presets,
  revisions, conversations and idempotent events; Core sends opaque run specs,
  supervisor resolves allowlisted executables without shell and assigns a
  per-run Job Object. Unknown effects are never blind-retried.
- IPC/UI: authenticated additive commands 191–192/event 46; Electron exposes
  only bounded state, counts, protocol/hash and `core_control_level`; raw frames,
  prompts, outputs, credential values and paths are excluded.
- Fresh checks: Rust focused/full checks, protocol check, TypeScript typecheck,
  focused adapter Vitest, `cargo fmt --all -- --check` and `git diff --check`.

## Plan 46 — Agent Role Profiles v1 (2026-08-31)

- Contract/runtime: bounded versioned profile with typed input/output
  contracts, `human`/`ai` execution mode, canonical SHA-256 hash and runtime
  snapshot pinned to profile revision. Effective grants are Core-side
  `parent ∩ policy ∩ registry ∩ requested`; profile text is not authority.
- Storage/recovery: additive SQLite schema v47 stores metadata-only current
  profiles and immutable revisions; v46→v47 uses backup-before-migrate.
  Runtime instances/proposals are transient; duplicate, stale, cancel and
  unknown outcomes remain non-success and are not blindly retried.
- IPC/UI: authenticated additive commands 193–194/event 47; Electron panel is
  metadata-only and excludes raw prompts, credentials, executable code and
  hidden reasoning.
- Focused checks: Core contract/recovery tests 3/3, `cargo check -p
  evohime-core -p evohime-local-storage -p evohime-desktop-ipc`, `npm run
  check:protocol`, `npm run typecheck`, focused Vitest 1/1. Full regression,
  clippy and Windows-only packaging gates remain required before release.
## План 47 — Skill Trust Pipeline v1

Подтверждено в текущем checkout: offline deterministic scanner и stable
finding codes, redacted fingerprints, hash/version-bound decisions, Core gate
для load/reference/capability selection, optional fail-closed review contract,
metadata-only IPC projection и SQLite schema 48. Focused evidence: `skill_trust_pipeline`
4/4, `skill_registry` 4/4, `skill_trust_pipeline_store` 1/1, protocol check и
SkillCatalogPanel regression. Полные release gates выполняются ниже отдельными
командами и не заменяются этим focused набором.
# Plan 48 — Team SOP Protocols v1 (2026-08-31)

- Core v1 validates bounded role refs, phases, handoffs, review loop and
  completion evidence; TeamSession pins canonical protocol hash.
- SQLite schema v49 stores metadata-only definitions/revisions/sessions.
- Authenticated IPC 195–196/event 48 and Electron metadata-only UI are additive;
  grants remain Core-owned and unknown effects are never blindly retried.
- Focused evidence: Core 2/2, storage 1/1, Electron 1/1, protocol/typecheck,
  fmt and diff-check.

## План 49 — Resumable Conversation Event Log v1 (2026-08-31)

- Contract/storage: envelope v1, 64 KiB payload and 200-event page bounds,
  SQLite schema v50, transactional user-message acceptance, per-conversation
  sequence, stable client id/hash dedup, before/after cursors and logical
  compaction retention metadata.
- Runtime/security: Core projects existing activity into one redacted log;
  authoritative payload never crosses desktop IPC, streaming remains transient,
  finalized/failed is durable, child projection is summary-only and retry never
  repeats a task or unknown effect.
- IPC/UI: authenticated additive commands 197–198/event 49 and StartTask fields
  6–7; Electron detects gaps/conflicts/duplicates, reconciles only by client id,
  resumes after the last sequence and exposes sending/retry/failed state.
- Evidence: storage conversation tests 7/7, Core conversation tests 6/6,
  idempotent StartTask IPC 1/1; full Rust — Core 654 unit + 28 integration,
  local storage 236, desktop IPC 36; Electron 499 passed / 2 source-update
  tests штатно skipped. `check:protocol`, typecheck, production build, bundle
  security check, `cargo fmt --check`, strict Clippy и `git diff --check`
  прошли. Evidence не содержит raw transcript, credentials, PII или absolute
  runtime paths.
| Memory Governance v1 (plan 50, implemented 2026-09-01) | durable storage schema v51; Core `MemoryWriteGate`; typed authority/durability/confidence; independent evidence guard; existing authenticated memory IPC and metadata-only OperationsPanel | additive migration with legacy safe defaults; invalid/secret/unverified records fail before SQL; pending/model/ambient records stay non-retrievable until validation and confirmation | disable extraction or withhold memory capability; preserve redacted metadata/tombstones; no blind replay of external effects | Core governance 3/3, local-storage memory 18/18, full Core 657 + integration tests, local-storage 236, desktop-ipc 36; Electron 499 passed and 2 skipped; protocol/typecheck and diff-check passed; evidence contains no credentials, raw body or PII |
| Causal Collaboration Bus v1 (plan 51, implemented 2026-09-01) | Core typed envelope, TeamSession-pinned routing, retained-child sequence substrate, SQLite schema v52, authenticated IPC 199–200/event 50, metadata-only Electron panel | additive migration; 32 KiB payload / 64 KiB envelope / 128-message inbox bounds; duplicate and compare-and-set delivery; subscription state is ephemeral; unknown dispatch is not retried | disable additive commands/events; preserve v51 backup on migration failure; reconcile unknown explicitly; no provider/tool/artifact side effects | Core 660/660 unit + focused module tests, local-storage 237/237, desktop-ipc doc tests; protocol generated; Electron typecheck/test and strict lint gates recorded for release commit; evidence contains no payload bodies, credentials, prompts, transcripts, absolute paths or PII |
| Conversation Workbench v1 (plan 52, implemented 2026-09-01) | Read-only Core composer over conversation event log; schema v52; authenticated IPC command 201/event 51; six capability-aware tabs; shell ChatStore presentation state | scope/cursor/limit bounds; metadata-only redaction; Tasks/Usage available; Files/Diff/Terminal/Browser typed unavailable; no effects | disable 201/51; clear projection on conversation switch; fresh snapshot after restart/stale cursor; no Core migration/store or blind retry | Core Workbench 2/2 focused tests; Rust check/fmt; Electron protocol/typecheck; Electron suite 500+ passed with source-update tests skipped; ChatStore per-conversation bounds; no raw content, credentials, prompts, paths or PII |

## Plan 53 — Diagnostics & Support Bundle v2 (2026-09-01)

- Contract/runtime: authenticated command 202 returns ephemeral schema-v2 JSON
  with `PASS/WARN/FAIL/SKIPPED` health results, measured duration, bounds,
  redaction omissions, metadata-only selected run references and SHA-256 hash.
  No SQLite migration/store or external effect is introduced.
- Export/UI: Electron main creates a local store-only ZIP with manifest,
  health/runtime/errors/events/logs, issue draft and redaction report; the
  final archive scan rejects credential/path fixtures. Settings preview shows
  Core state and redaction summary before save, and draft copying remains
  local. No upload/publication exists.
- Evidence: Core check, Electron support-bundle 2/2 and shell bridge 56/56,
  `npm run check:protocol`, `npm run typecheck`, `cargo fmt --all -- --check`
  and `git diff --check` passed; full Rust/Electron regression gates are run
  at release time. Evidence contains no credentials, raw payloads or PII.

## Plan 54 — Human Work Items v1 (2026-09-01)

- Contract/storage: Core-owned bounded `HumanWorkItem`, typed `Text`/`Choice`
  response schema, optimistic transitions and schema v53 JSON/transition store.
  The common migration ladder retains backup-before-migrate behaviour.
- Security/recovery: a shell submission is data rather than approval or grant;
  expiry is terminal, restart replays durable state only, and Team SOP bindings
  require a pinned human execution-mode slot. There is no v1 external dispatch.
- IPC/UI: authenticated command 203/event 52 and Electron Inbox projection;
  raw model prompts, credentials, hidden reasoning and approval payloads are
  excluded. Focused Core contract/recovery and Electron privacy tests accompany
  the full Rust/Electron protocol, typecheck and diff-check gates.

## Plan 55 — Agentic Browser Session v1 (2026-09-01)

- Contract/storage: Core-owned lifecycle, page revision/fingerprint refs,
  Agent/Human control generation, bounded snapshots and SQLite schema v54
  metadata store. The store contains no DOM, cookies, credentials, CDP URL or
  host path.
- Security/recovery: stale refs and takeover races fail closed; raw selector/
  env-CDP legacy route is disabled; missing packaged backend is typed unavailable
  and no browser effect is claimed. The packaged backend is `EvoHime.exe`,
  launched by Core under supervisor Job Object; network policy runs at the
  request boundary and rejects private resolved IPs and blocked schemes.
- IPC/UI: authenticated additive command 204/event 53 and metadata-only
  `AgenticBrowserSessionPanel`; protocol/typecheck tests prove no direct CDP or
  sensitive payload projection. Focused Core/storage tests cover lifecycle,
  stale/takeover, binary ArtifactStore objects and metadata round-trip.

## Plan 57 — Plan Artifact v1 (2026-09-01)

- Contract: `cargo test -p evohime-local-storage plan_artifact` — PASS;
  `cargo test -p evohime-core plan_artifact` — PASS.
- Integration: `cargo check -p evohime-core -p evohime-desktop-ipc` — PASS;
  `npm run check:protocol` — PASS; `npm run typecheck` — PASS.
- Redaction/authority: only bounded metadata events are emitted; renderer sends
  explicit Core actions and no direct database, filesystem, credential or
  effect authority. Fault/recovery scenarios remain represented by typed
  `stale`, `invalid_transition` and `unknown_outcome` states.
- Evidence is tied to the task commit; no credentials, raw prompt/output,
  absolute paths or personal data are included.

## Plan 56 — Artifact Handoff Registry v1 (2026-09-01)

- Core/storage: `artifact-handoff/v1`, bounded semantic revisions, lifecycle,
  metadata-only lineage/handoffs/acceptance and schema v55 additive migration;
  existing ArtifactStore remains the only byte owner.
- IPC/UI: authenticated additive command 205/event 54 and Electron
  `ArtifactHandoffRegistryPanel`; refs/projection only, with secret/raw
  prompt/output rejection and no capability expansion.
- Evidence: focused Core/storage tests, `cargo check`, generated protocol
  check, Electron typecheck and `git diff --check`; no credentials, raw
  payloads, transcripts, absolute paths or PII are included.

## Plan 58 — Workspace State Checkpoints v1 (2026-09-01)

- Contract: `evohime_core::workspace_state_checkpoints` is independent from
  immutable `TaskCheckpointV1`; it captures bounded regular files, computes
  deterministic SHA-256 hashes, excludes VCS/build/dependency directories and
  rejects symlink/reparse entries.
- Storage: additive schema v57 creates metadata and restore-journal tables;
  snapshot metadata is bounded and snapshot bytes remain outside the renderer
  and user Git history. Existing build snapshot IPC is the compatibility
  surface and now calls the conflict-safe plan-58 restore adapter.
- Recovery/security: preflight rechecks every captured file immediately before
  the first write; dirty user/external files produce typed conflict and no
  overwrite. The adapter does not mutate task history, SQLite task state,
  credentials or external effects.
- Checks: `cargo fmt --all`, focused Core contract tests (3 PASS), local-storage
  storage test (1 PASS), recovery integration test (1 PASS), plus the final
  workspace/package/protocol checks recorded with the task commit. Additive
  desktop IPC tag 209, generated bindings, Core dispatch and the Electron
  developer panel cover all five explicit operations; restore conflicts are
  journaled and task projection restore remains independent from file restore.
## Plan 64 — Workspace Bootstrap Manifest v1 (2026-09-02)

- Contract/security: bounded schema and hash validation, allowlisted local
  discovery, exact trust approval, relative-path checks, deny-by-default
  network handling, and unsupported-effect fail-closed behavior.
- Durability/recovery: additive SQLite schema v62, exact hash/fingerprint cache,
  single-flight leases, stale lease fencing to `unknown_outcome`, and prepared
  result deduplication.
- IPC/UI: authenticated additive command 215/event 61, generated bindings, and
  Electron developer panel with metadata-only event projection.
- Checks: focused Core/storage tests, schema migration test, cargo check,
  protocol generation/check, Electron typecheck, cargo format and diff-check.
  Evidence contains no credentials, raw process output, environment or PII.
## Plan 65 — Team Coordination Policies v1 (2026-09-02)

- Contract: versioned bounded TeamSpec with four policies; Core validates
  selector targets, directed handoff owner, event refs and loop limits.
- Durability: additive SQLite schema v63 stores policy revisions and fenced
  idempotent coordination state; restart uses persisted state, no blind effect
  retry is introduced.
- IPC/UI: authenticated additive command 216/event 60, generated bindings and
  Electron metadata-only developer panel; Core remains the only authority.
- Checks: focused contract/recovery/storage tests, cargo check, protocol check,
  Electron typecheck and full Electron regression. Evidence excludes secrets,
  raw prompts/outputs, absolute paths and PII.
## Plan 95 — Team Coordination Strategies v1 (2026-09-03)

- Contract: versioned Core-owned `TeamCoordinationStrategy` with
  RoundRobin/RuleSelector/ModelSelector/HandoffSwarm/GraphDirected; eligible
  roles are derived from the TeamSpec roster before selection, and model input
  is restricted to typed `ParticipantIdentity`.
- Runtime/security: explicit deterministic fallback only, bounded team and
  repeated-selection limits, immutable `session_id`/strategy revision/
  protocol hash fencing, and protocol-snapshot producer/consumer validation
  before handoff/graph dispatch. No capability grant or effect is performed by
  selection; route denial is fail-closed.
- Durability/client: additive idempotent
  `team_coordination_strategy_snapshots` storage with optimistic versioning;
  authenticated existing command 216/event 60 operation `select_strategy` and
  bounded Electron projection. No raw prompts, rationale, credentials,
  transcripts or PII are exposed.
- Checks: Core contract 5/5, local-storage strategy snapshot 1/1, prior
  policy regression 3/3, cargo fmt, protocol/typecheck and diff-check; focused
  evidence is reproducible and redacted. Unknown/stale/denied outcomes do not
  retry an external effect.
## Plan 66 — Typed Agent Handoff Contract v1 (2026-09-02)

- Contract: versioned bounded HandoffPacket, structured context budget,
  provenance and explicit Proposed/Accepted/Active/Completed plus rejection,
  expiry, failure and return outcomes.
- Durability/recovery: additive SQLite schema v64, duplicate/stale fencing,
  pending state persistence and expiry-safe transitions; no implicit grant or
  credential inheritance.
- IPC/UI: authenticated additive command 217/event 62, generated bindings and
  Electron metadata-only lifecycle panel.
- Checks: focused contract/recovery/storage tests, schema migration, cargo
  check/clippy, protocol check, Electron typecheck and full Electron regression.
  Evidence excludes secrets, raw prompts/outputs, absolute paths and PII.

## Plan 96 — Memory Views & Adaptive Recall v1 (2026-09-03)

- Contract: Core-owned hierarchical logical scopes and versioned MemoryView
  with bounded roots/depth, separate read/write rights and explicit shared
  read-only support; invalid hierarchy, control input and write-without-read
  fail closed.
- Runtime: Shallow/Deep/Auto modes are typed and bounded by the view; Core
  applies deterministic explainable composite lexical/freshness/provenance
  scoring only after scope authorization. Each decision records a read-barrier
  generation for explicit background-ingestion consistency semantics.
- Durability/client: additive idempotency/version-fenced view and barrier
  tables; authenticated command 244/event 89; Electron metadata-only panel
  for save/inspect/recall. Memory bodies, secrets, prompts and hidden
  reasoning remain outside the projection.
- Checks: Core contract 4/4 plus external contract 2/2 and recovery 1/1,
  local-storage 1/1, strict clippy, cargo check/fmt, protocol/typecheck,
  focused UI 1/1 and full Electron regression 107 passed files / 531 passed
  tests / 2 source-update tests skipped. Evidence is redacted.

## Plan 101 — Knowledge Source Registry v1 (2026-09-02)

- Contract: separate versioned KnowledgeSource/Binding/View/Chunk/Hit types,
  source lifecycle, sensitivity/trust, role/project/workflow targets and
  source revision/locator provenance; Knowledge remains separate from Memory.
- Runtime/durability: additive SQLite schema v78 for sources, bindings,
  manifests and chunks; monotonic source revisions, Ready-only authorized
  KnowledgeView, bounded keyword index/retrieval and stale/secret fail-closed
  behavior; scripts/macros and embedded fetch are not executed.
- IPC/UI: authenticated additive command 232/event 77, generated bindings and
  Electron metadata-only Knowledge Sources panel; raw chunks, credentials,
  prompts, outputs and absolute paths stay out of the renderer projection.
- Checks: focused Core contract/retrieval and storage revision tests, cargo
  fmt/check/clippy, migration check, protocol check, Electron typecheck,
  focused UI test, full Electron regression and native package smoke PASS.
  Evidence excludes secrets, raw prompts/outputs, absolute paths and PII.

## Plan 109 — KnowledgeCollection bindings (2026-09-03)

- Contract/runtime: Core-owned versioned bounded collection of unique source
  references with retrieval profile and scope; no source/chunk duplication and
  no second RAG authority.
- Storage/IPC/UI: monotonic collection metadata in the existing Knowledge
  Source Registry store, authenticated `collection_register` and
  `collection_get`, and metadata-only reuse of the existing Electron panel.
- Checks: focused Core contract, local-storage monotonic revision, protocol,
  typecheck and Electron regression; evidence excludes raw corpus, credentials,
  prompts, outputs, absolute paths and PII.

## Plan 98 — Durable Remote Task Bridge v1 (2026-09-03)

- Contract/runtime: versioned Core-owned `RemoteTaskToolset` and
  `RemoteTaskRecord`; submit/status/poll/result/cancel lifecycle, bounded
  payload hash, poll lease, monotonic versions, separate transport status and
  artifact-ref-only completed results.
- Storage/IPC/UI: durable metadata table, authenticated additive command 251 /
  event 96, replay mapping and metadata-only Electron panel. MCP and
  Integration Provider use the same provider-neutral bridge; credentials/raw
  provider payload stay outside the record and projection.
- Checks: Core contract/recovery, storage monotonicity, cargo check/clippy,
  protocol/typecheck, authenticated IPC and full Electron regression PASS.
  Unknown outcomes are not success and are never blindly retried.

## Plan 100 — Workspace Sets v1 (2026-09-02)

- Contract: versioned bounded WorkspaceSet with up to 8 roots, unique aliases,
  per-root grants/kind/VCS/revision identity, canonical root-qualified refs and
  typed validation errors.
- Runtime/recovery: durable schema v77 definitions, idempotency,
  version-fenced update, bind snapshots with exact set/root hash and restart
  recovery; cross-root search enforces per-root grant and traversal bounds.
- IPC/UI: authenticated additive command 231/event 76, generated bindings and
  Electron metadata-only Workspace Sets panel; canonical paths and sensitive
  payloads remain Core-only.
- Checks: focused Core contract/search tests, storage/version/migration tests,
  cargo fmt/check/clippy, protocol check, Electron typecheck, full Electron
  regression (103 files passed, 527 tests passed, 2 skipped) and native package
  smoke PASS. Evidence excludes secrets, raw prompts/outputs, absolute paths
  and PII.

## Plan 80 — Project Instruction Stack v1 (2026-09-02)

- Contract: Core-owned allowlisted discovery, frontmatter normalization,
  canonical paths, deterministic activation/precedence, source hashes and
  revisions for global/workspace/nested/AGENTS rules.
- Safety/bounds: 64 files, 64 KiB per rule, 256 KiB snapshot and 16 384 token
  budget; symlink/path escape, authority metadata, malformed input and
  overflow fail closed without silent truncation; markdown is never executed.
- Durability/runtime: additive SQLite schema v76, immutable snapshots,
  idempotency and restart-safe enabled/revision state; model context pins the
  snapshot hash and provenance includes rule hash/revision metadata.
- IPC/UI: authenticated additive command 230/event 75, generated bindings and
  Electron metadata-only Project Instruction Stack panel.
- Checks: cargo fmt/check/clippy, focused Core discovery/contract and storage
  tests, protocol check, Electron typecheck, full Electron regression (102
  files passed, 526 tests passed, 2 skipped) and native package smoke PASS.
  Evidence excludes secrets, raw prompts/outputs, absolute paths and PII.

## Plan 79 — Team Coordinator v1 (2026-09-02)

- Contract/runtime: bounded versioned `TeamWorkItem`, deterministic
  capability/output matching, consultations, decomposition/reassignment and
  managerial review with independent security/acceptance gates.
- Durability: additive SQLite schema v75 with revision-fenced work items and
  assignment/consultation/decision records; stale and unavailable outcomes
  remain typed.
- IPC/UI: authenticated additive command 229/event 74, generated bindings and
  projection-only Electron panel for queue, roster/load, assignments and
  escalation.
- Redaction: no secrets, raw prompts/outputs, grants, executable identities,
  absolute paths or PII in the coordinator contract or release evidence.

## Plan 77 — Headless Core CLI v1 (2026-09-02)

- Contract: Core-owned bounded RunRequest, `evohime.cli.event/v1`, explicit
  human/one-shot/NDJSON modes, stable exit-code mapping and redacted payloads.
- Runtime/client: authenticated named-pipe role `cli`, existing Core task and
  workflow commands, detached acceptance, status/watch/cancel and reconnect
  from event cursor; `resume` is a safe follow alias over that cursor, with no
  direct DB or second agent runtime.
- Packaging: official Windows `eva.exe` companion is included in the native
  package; Node/Python are not required by the CLI.
- Checks: CLI unit tests (3), Core contract tests (2), cargo check/fmt/clippy,
  package smoke, protocol check, Electron typecheck and full Electron
  regression: 99 files passed, 523 tests passed, 2 skipped. Evidence excludes
  secrets, raw prompts/outputs, absolute paths and PII.

## Plan 76 — Safe UI Extension Framework v1 (2026-09-02)

- Contract: versioned bounded `UiExtensionManifest`, declarative contribution
  kinds, Core-owned trust/compatibility metadata, install-disabled lifecycle,
  optimistic revision fence and fail-closed unknown bindings.
- Durability/safety: additive SQLite schema v73 stores scoped installed state;
  restart does not auto-enable extensions; arbitrary renderer code,
  shell/filesystem/network bindings and path traversal are rejected.
- IPC/UI: authenticated additive command 227/event 72, generated bindings and
  Electron metadata-only UI Extensions panel.
- Checks: 2 focused Core unit tests, schema 73 migration test, strict clippy,
  protocol generation/check, typecheck, focused UI test and full Electron
  regression: 99 files passed, 523 tests passed, 2 skipped. Evidence excludes
  secrets, raw prompts/outputs, absolute paths and PII.

## Plan 75 — Typed Context References v1 (2026-09-02)

- Contract: versioned ContextRef/ResolvedContextRef, closed built-in kinds,
  availability/projection enums, exact revision/hash binding and bounded
  resolver metadata.
- Safety/runtime: lazy deterministic context budget, path traversal/SSRF
  rejection, untrusted referenced content and no capability widening; mutable
  aliases resolve to concrete evidence before model use.
- Durability/IPC/UI: additive SQLite schema v72, authenticated command 226 /
  event 71 and Electron metadata-only resolver/budget panel.
- Checks: focused Rust resolver tests, schema migration test, cargo
  check/clippy, protocol check, Electron typecheck, focused UI test and full
  Electron regression. Evidence excludes secrets, raw prompts/outputs,
  absolute paths and PII.

## Plan 74 — Declarative Agent Component Registry v1 (2026-09-02)

- Contract: stable public provider IDs, typed descriptors, separate
  spec/component versions, built-in trust allowlist, bounded config/refs and
  canonical serialization.
- Safety/loading: schema/type/version/dependency validation, explicit migration,
  fail-closed unknown/untrusted providers, cycle detection and raw-secret
  rejection; no arbitrary dynamic code loading.
- Durability/IPC/UI: additive SQLite schema v71, authenticated command 225 /
  event 70, bounded metadata-only Electron inspect/diff/migration surface.
- Checks: focused Rust contract tests, schema migration test, cargo
  check/clippy, protocol check, Electron typecheck, focused registry UI test
  and full Electron regression. Evidence excludes secrets, raw prompts/outputs,
  absolute paths and PII.
## Plan 73 — Dependency-Aware Task Graph v1 (2026-09-02)

- Contract: bounded typed execution tasks/dependencies, DAG validation,
  deterministic ready-set, typed statuses, grants ceiling and immutable
  completed revisions.
- Replanning: atomic revision-fenced semantic patch; unknown references and
  cycles reject the whole patch; only downstream non-completed tasks become
  invalidated.
- Durability/IPC/UI: SQLite schema v70, authenticated additive command 224 /
  event 69 and Electron metadata-only graph projection; renderer has no graph
  authority or effect execution.
- Checks: focused Rust graph tests, schema migration test, cargo check/clippy,
  protocol check, Electron typecheck and full Electron regression. Evidence
  excludes secrets, raw prompts/outputs, absolute paths and PII.
## Plan 71 — Workflow Optimization Lab v1 (2026-09-02)

- Contract: bounded versioned OptimizationRun/Candidate, declarative mutations,
  multi-metric objective, constraints and train/validation/holdout semantics.
- Runtime: candidate evaluation uses the Core Agent Benchmark Matrix with
  frozen suite/policy; limits and security regressions fail closed; durable
  SQLite schema v68 preserves run/candidate metadata and explicit promotion.
- IPC/UI: authenticated additive command 222/event 67, generated bindings and
  Electron metadata-only offline lab projection.
- Checks: focused Rust contract, cargo check/clippy, protocol check, Electron
  typecheck and full Electron regression; evidence excludes credentials, raw
  benchmark output, prompts, absolute paths and PII.
## Plan 72 — Core Topic/Subscription Event Bus v1 (2026-09-02)

- Contract: versioned typed Topic/Event/Subscription, correlation/causation,
  exact/prefix/type selectors, bounded payloads and capability requirements.
- Delivery: ephemeral and durable modes, SQLite schema v69, ACK/NACK with
  bounded retries, dead-letter records, idempotent event identity and crash
  reconciliation to unknown without blind retry.
- IPC/UI: authenticated additive command 223/event 68 and Electron
  metadata-only projection; no external broker or renderer authority.
- Checks: focused Rust contract/recovery/schema tests, cargo check/clippy,
  protocol check, Electron typecheck and full regression (96 files passed,
  520 tests passed, 2 skipped). Evidence excludes secrets, raw payloads,
  credentials, absolute paths and PII.
## Plan 70 — Code Diagnostics Feedback Loop v1 (2026-09-02)

- Contract: Core-owned registered providers, bounded versioned diagnostics,
  canonical workspace/file binding and SHA-256 snapshot hashes.
- Delta/gate: durable snapshots and deltas classify introduced, resolved and
  persisting diagnostics; stale bindings are rejected and quality gate returns
  typed blocked/passed outcomes.
- IPC/UI: authenticated additive command 221/event 66, generated bindings and
  Electron metadata-only Problems projection.
- Checks: focused Rust contract/storage tests, cargo fmt/check, protocol check,
  Electron typecheck and full Electron regression (94 files passed, 518 tests
  passed, 2 skipped). Evidence excludes credentials, raw diagnostics, prompts,
  absolute paths and PII.
## Plan 69 — Runtime Intervention Pipeline v1 (2026-09-02)

- Contract: typed hook phases, deterministic ordering, explicit decisions,
  handler modes/failure policy, mutation audit hashes and reentrancy limits.
- Runtime safety: fail-closed security handlers, approval separation and
  bounded Core-only evaluation; renderer/plugins cannot gain authority.
- IPC/UI: authenticated additive command 220/event 65, generated bindings and
  Electron metadata-only diagnostics panel.
- Checks: focused contract/recovery tests, cargo fmt/check/clippy, protocol
  check, Electron typecheck and full Electron regression. Evidence excludes
  secrets, raw prompts/outputs, absolute paths and PII.
## Plan 68 — Experience Replay Library v1 (2026-09-02)

- Contract: bounded episodic records/steps, typed outcomes, evidence-backed
  score, scope/sensitivity/retention metadata and deterministic content hash.
- Write/recovery: Write Gate rejects missing evidence, unsafe refs and unknown
  outcome; duplicate-safe additive SQLite schema v66 and bounded context
  projection preserve advisory/non-authoritative semantics.
- IPC/UI: authenticated additive command 219/event 64, generated bindings and
  Electron metadata-only experience panel.
- Checks: focused contract/recovery/storage/migration tests, cargo fmt/check/
  clippy, protocol check, Electron typecheck and full Electron regression.
  Evidence excludes secrets, raw prompts/outputs, absolute paths and PII.
## Plan 67 — Schema-Driven Agent Configuration v1 (2026-09-02)

- Contract: versioned five-layer schema, typed field/registry/apply enums,
  semantic patches, diagnostics, restart semantics and deterministic effective
  snapshot hash.
- Durability/safety: additive SQLite schema v65, optimistic revision fencing,
  redacted credential state, unknown/executable-like fields rejected, active
  snapshots immutable.
- IPC/UI: authenticated additive command 218/event 63, generated bindings and
  Electron metadata-only schema/snapshot/action panel.
- Checks: focused contract/recovery/storage/migration tests, cargo fmt/check/
  clippy, protocol check, Electron typecheck and full Electron regression.
  Evidence excludes secrets, raw prompts/outputs, absolute paths and PII.
## Plan 102 — Agent Git Change Sets v1 (реализован 2026-09-09)

- Core captures the live Git baseline, validates the Core-derived workspace
  binding, classifies pre-existing/external/secret/ambiguous paths, and builds a
  bounded candidate from only agent-authored or approved-tool paths.
- Schema v94 adds optimistic `revision` and durable idempotency outcomes to the
  existing change-set storage; migration coverage includes the v93 → v94 path.
- Idempotency is claimed before dispatch: concurrent duplicates are blocked,
  completed responses are replayed, and pending claims remain explicit
  reconciliation-required state. Git subprocesses have a bounded 120-second
  timeout; post-dispatch failures remain unknown and are not retried blindly.
- `reconcile` performs evidence-only recovery of a pending commit: it records
  only an exact parent/message/path match as committed, reopens preflight only
  when no effect is proven, and otherwise persists an explicit unknown state.
- Additive authenticated IPC command 233/event 78, generated bindings and the
  Electron panel expose only bounded redacted metadata and explicit actions.
- Commit uses fresh preflight, stages only approved paths, then uses
  `git commit --only` and NUL pathspec input; shared index,
  force/reset/rebase/push, identity spoofing and secret payloads are excluded.
  A durable `commit_pending` marker makes dispatch/persistence crash windows
  reconciliation-required; keep/undo are Core-owned and stale/unknown outcomes
  are typed.
- Incremental Change and Task Worktree integrations use durable IDs checked by
  Core; terminal runs, missing records, non-ready worktrees and base-HEAD drift
  are rejected before the Git change set is stored.
- Rust regression coverage includes a staged unrelated-path exclusion and a
  committed undo/revert path with baseline reconciliation; the tests are
  compiled locally and executed by the Rust CI job.
- Persisted change-set and candidate metadata are revalidated for version,
  canonical hashes, bounded paths, commit IDs and secret exclusion before any
  Git effect.
- Malformed observe/candidate JSON is rejected with a typed invalid-payload
  outcome instead of being replaced by permissive defaults.
- Core independently enforces 32 KiB workspace-root and 256-byte operation
  reference limits in addition to adapter-level validation.
- Fresh local checks for this implementation: Rust `cargo check` on the three
  affected crates, generated protocol check, and both Electron TypeScript
  projects. The full Rust/Electron/package acceptance suite is intentionally
  reserved for GitHub Actions and was not run locally.

## Plan 90 — Runtime Stall Guard (2026-09-02)

- Static detector scans known sync filesystem/process/sleep/network/database
  APIs and emits a bounded machine-readable JSON report.
- Findings carry stable fingerprints and explicit suppression reason; report
  excludes absolute paths and sensitive arguments. Detector never executes code.
- Windows CI runs the smoke gate; local `runtime-stall-guard.tests.ps1` passed.

## Plan 103 — Stateful Tool Workbench Sessions (2026-09-02)

- Existing Capability Workbench v1 is the authoritative implementation:
  lifecycle/revision, bounded scope/concurrency, leases, capability-filtered
  tools, reset/degraded recovery and metadata-only snapshots.
- Reuse evidence: focused Core/storage/IPC/UI tests and full Electron regression;
  no second authority or duplicate transport was introduced.
- Snapshot validation rejects secrets, process handles and forbidden private
  state; unknown/unavailable backend outcomes remain typed and fail closed.

## Plan 91 — Architect-Editor Model Pipeline (2026-09-02)

- Schema 80 stores the versioned Core-owned pipeline and typed EditIntent with
  content hash and exact workspace revision fence.
- Additive IPC command/event tags 234/79 expose only bounded redacted metadata;
  Electron UI is projection/action-only and does not receive hidden reasoning or
  capability grants.
- Evidence: focused Rust tests, clippy with `-D warnings`, generated protocol
  check, Electron typecheck/tests and `git diff --check`.

## Plan 81 — Event Visualizer Registry (2026-09-02)

- Schema 81 and IPC tags 235/80 provide versioned descriptors, deterministic
  matchers, built-in visualizers and a safe generic fallback.
- Extension descriptors are bounded/redacted and cannot claim host-controlled
  security rendering; renderer receives projection/action metadata only.
- Evidence: focused Rust tests, storage round-trip, clippy `-D warnings`,
  protocol check, typecheck, full Electron regression (528 passed, 2 skipped),
native package smoke and `git diff --check`.

## Plan 82 — Context Mentions (2026-09-02)

- Explicit user-only lexer covers file/folder/git/diagnostics/terminal/artifact
  syntax and rejects traversal/control/oversized locators.
- Core reuses Typed Context References v1 for revision/hash, sensitivity and
  bounded projections; untrusted imported text cannot trigger expansion.
- Evidence: three focused Core tests, clippy `-D warnings`, full Electron
  regression (528 passed, 2 skipped), native smoke and `git diff --check`.

## Plan 83 — Reasoning Operator Library (2026-09-02)

- Schema 82 and IPC tags 236/81 provide typed Generate/Review/Revise/Ensemble
  definitions and bounded proposal requests.
- Operators remain Core-owned computation only; no tool/capability/mutation
  authority is inferred from model output.

## Plan 84 — Output Guardrail Pipeline (2026-09-02)

- Schema 83 and IPC tags 237/82 provide typed Validate/Transform/Redact stages
  and bounded evaluation with three retries.
- Evidence: focused guardrail tests, clippy, protocol/typecheck and
  `git diff --check`; existing Sensitive Data Guardrails remain authoritative.
- Evidence: focused Core tests, storage migration, clippy `-D warnings`,
  protocol/typecheck, regression and `git diff --check`.

## Plan 92 — Privacy & Telemetry Governance (2026-09-03)

- Core-owned per-category consent and typed `TelemetryEventV1` use an
  allowlisted metadata dictionary; unknown properties and sensitive markers
  fail closed before persistence or any possible egress.
- Schema 88 and authenticated IPC command/event 242/87 provide a bounded
  offline queue, deterministic event-id deduplication, idempotency claims and
  revoke/clear lifecycle. No provider SDK or external network sink is enabled;
  diagnostics remain a separate category.
- Evidence: focused Core 3/3, local-storage 3/3, clippy `-D warnings`,
  generated protocol check, TypeScript typecheck, Electron regression 528
  passed/2 skipped, UI smoke test and `git diff --check`; evidence is
metadata-only and contains no credentials, prompts or raw output.

## Plan 94 — Conversation Bridge Adapters (2026-09-03)

- Core contract: provider allowlist, durable `ConversationBridge`/
  `ThreadBinding`, explicit principal pairing, revision-fenced revoke and
  typed attention/approval/Human Work Item command kinds.
- Runtime/storage: schema 89, bounded inbound queue with message-id
  deduplication, stored principal checks before bind/inbound/remote command,
  redacted outbound metadata projection; no network ingress or credentials.
- IPC/UI: authenticated additive command/event 243/88, generated bindings,
  metadata-only panel and typed bridge API. Evidence: Core 3/3, storage 1/1,
  clippy `-D warnings`, protocol/typecheck, focused UI 1/1 and full Electron
  regression 530 passed/2 skipped; `git diff --check` passed.

Plan 97: Core unit 3/3, external contract 1/1, recovery 1/1, storage fence 1/1;
Core check/clippy, protocol check, typecheck и focused UI 1/1 passed. Projection
не содержит credentials, prompts, hidden reasoning, host paths или raw output;
direct apply требует approved Revision-Safe tool boundary.

Plan 104: Core unit 3/3, external contract/recovery 1/1 each, storage fence and
dedup 1/1; Core check/clippy, protocol/typecheck and focused UI 1/1 passed.
Redaction excludes provider tokens, prompts, credentials, host paths and raw
conversation bodies from IPC/UI projection; high-risk remote approval is
denied without desktop grant.

Plan 105: Core unit 2/2, external contract/recovery 1/1 each, storage metrics
1/1; Core check, protocol/typecheck и focused UI 1/1 passed. Cache keys include
segment hashes and context/policy versions; secrets, raw prompts and credentials
не попадают в storage или IPC projection, keepalive default is zero.

Plan 106: Core contract 3/3, external contract/recovery 1/1 each, storage
optimistic fence 1/1; `cargo fmt --all -- --check`, Core/local-storage/IPC
check, protocol check, Electron typecheck и focused UI 1/1 passed. The
versioned envelope is hashed deterministically, rehydration rejects stale
policy/capabilities, and unknown outcome cannot jump directly to success. IPC
248/event 93 is additive and the renderer receives bounded redacted projections
only.

Plan 107: Core unit 2/2, external contract/recovery 1/1 each, storage fence
1/1; Core check/clippy, protocol check, Electron typecheck and focused UI 1/1
passed. Full Electron regression was run after the previous plan and the new
surface is included in the same bounded renderer model. Repeated independent
feedback is required before consolidation; the resulting candidate is
persisted by Continual Refinement as `proposed_for_refinement`, never activated
by Guided Calibration. Raw prompts/output, credentials and hidden reasoning
are excluded from storage and IPC projections; IPC 249/event 94 is additive.

Plan 108: Core unit 2/2, external contract 2/2, recovery 2/2; Core check,
strict clippy, protocol check, Electron typecheck and focused UI 1/1 passed.
The report is deterministic and hash/version-bound; specialized checks cover
Integration Provider, External Agent Adapter and Workbench. Registration is
ephemeral and atomic: injected before/after-prepare and duplicate faults return
rollback without committed instances. Disabled probes with effects, unknown
API versions, security assertion failures and instance mismatches fail closed.
No extension code, credentials, network or trust/capability grant is executed;
IPC 250/event 95 exposes only redacted bounded metadata.

Plan 99: existing termination contract evidence from Plan 63 plus Team
Coordinator routing-gate contract 1/1; Core check, termination/coordinator
focused tests and `git diff --check` passed. Guarded routing evaluates the
Core-owned policy/state/event before candidate selection; terminal decisions
fail closed, while UI evaluation exposes bounded reason/counters only.

Plan 110: Core unit 2/2, external contract 2/2, Collaboration Bus pre-delivery
integration 1/1, UI focused 1/1 and shell bridge regression 56/56 passed;
Core check/clippy, protocol check, Electron typecheck and `git diff --check`
passed. Fixed hook ordering and route/sensitivity/phase/duplicate guards are
Core-owned; verdicts are bounded and redacted, with no secrets, raw payload or
executable interceptor code in storage or IPC.

Plan 111: Project Instruction Stack focused contract 2/2, Prompt Cache
guidance-segment 1/1, existing project-instruction UI 1/1 and typecheck passed;
Core check, protocol check and `git diff --check` passed. Live-review confirmed
that registry/discovery, hierarchical precedence, scope/hash/source revision,
trust derivation and bounded metadata projection reuse the canonical plan-80
authority; no duplicate storage, Skills authority or secret content was added.
Plan 112: Batch Invocation Runtime contract/recovery 2/2, storage fence 1/1,
Electron focused panel/bridge checks and full Electron regression passed;
Core check/clippy, protocol check, typecheck and `git diff --check` passed.
Evidence covers bounded validated inputs, stable item/run refs, optimistic
durable transitions, restart-to-unknown recovery without blind retry, aggregate
and per-item redacted projection, and additive authenticated IPC command 253 /
event 98. No raw input, credentials, or capability authority is exposed.
Plan 113: Core cache contract/recovery and storage fence tests passed; default
Never, read-only manifest gating, authority-aware key, RequireFresh, TTL,
provenance, invalidation and bounded eviction are covered. Core check/clippy,
protocol check, typecheck, focused bridge/UI checks and full Electron regression
passed: 117 files, 541 tests passed, 2 E2E tests skipped by configuration.
No raw credentials or tool result bytes cross the projection.

Plan 114: Code-Anchored Intent Markers contract tests, Core check/clippy,
protocol check, Electron typecheck and full Electron regression passed.
Evidence covers typed Question/EditRequest parsing from supplied comment ranges,
exact revision/range and bounded content hashes, provenance/stale/traversal
fail-closed behavior, ephemeral debounce/dedup gate, redacted projection and
explicit routing into ordinary `StartTask` (IPC 255/event 100). No marker,
prompt or source text is persisted or exposed through the projection.
Plan 115: Model Purpose Routing contract and storage-fence tests, Core
check/clippy, protocol/typecheck, focused UI and full Electron regression
passed. Evidence covers 13 typed purposes, canonical policy hash, SQLite
optimistic versioning, loaded policy affecting profile hint and NoTools ceiling,
purpose/policy provenance metadata, and separate Model Resilience retry/fallback.
IPC 256/event 101 is bounded and redacted; no credentials, prompts or hidden
reasoning cross the policy or renderer surface.

Plan 116: manager contract/runtime/storage tests, Rust check/clippy, actionlint,
protocol/typecheck, focused UI и полный Electron regression passed. Evidence
covers privacy-safe hardware fingerprint, exact hash/revision validation,
conservative fit/context, resumable bounded artifact verification, atomic
promotion, supervisor Job Object lifecycle with loopback `/v1/models` probe,
local-managed gateway/resilience mapping, optimistic durable records и redacted
IPC 257/event 102. Старые release-evidence, license, stall, privacy, receipt,
automation и evaluation gates прошли; credentials, prompts, outputs, executable
paths и model bytes отсутствуют в projections.

## Plan 117 — Architecture Snapshot & Drift Review v1 (2026-09-03)

Contract: bounded Core-owned snapshot with typed provenance and coverage;
candidate/unsupported facts remain non-verified. Extraction uses a fixed
allowlist, never executes repository content, and stores SHA-256 evidence refs.
SQLite schema 89 preserves the last accepted snapshot on refresh failure.
Deterministic delta covers components, relationships, boundaries and coverage;
review is baseline-hash fenced. Authenticated additive IPC command 258/event 103
and a bounded metadata-only Electron panel are included; unknown operations are
rejected. Focused Core/storage tests, rustfmt/check, protocol/typecheck and the
focused panel test passed before plan closure.

## Plan 144 — Modular component release (2026-09-04)

Manifest/package: `cargo test -p evohime-updater` 18/18; native package smoke,
component-update smoke (UI-only and mixed UI+native), license inventory and
documentation gates passed. The component marker is hash-bound, bounded and
published together with native artifacts and `ui-bundle.zip`.

Transaction/runtime: selected native apply preserves unselected files; the
mixed component-set test verifies native + versioned UI update, active-pointer
publication and preservation of Core. Transaction state records operation ID,
selected paths, backup scope, UI target and previous pointer for restart
recovery. Full installer remains the baseline for first install and complete
restore; compatible module updates use the fixed compatibility manifest.

Electron/CI: full Electron regression passed, including typecheck, production
build, bundle security checks and generated protocol check. Windows workflow
publishes the unified marker and component artifacts; no installed user client
was touched. Authenticode and production CDN remain outside this checkout's
release evidence.

## Plan 118 — Persistent Agent Organization Registry v1 (2026-09-04)

Contract and storage: Core unit tests 6/6; local-storage registry roundtrip and
idempotency 1/1; schema 90→92 migration 1/1. The migration backup is created
before the transaction, Guided Calibration v91 is activated, and registry v92
tables are installed atomically. Stable agent content hashes, lifecycle,
scope-safe acyclic reporting, exact Goal/RoleProfile references and typed
broken-binding outcomes are covered. No credentials, prompts, transcripts,
raw output, grants or process handles are persisted.

Runtime and recovery: assignments bind only existing task/run/team-session/
handoff records; no second scheduler or execution runtime is introduced.
Startup reconciliation maps assignments whose source disappeared to
`unknown_after_restart`; unknown is never reported as successful. Agent-keyed
cost is explicitly `unavailable` because no authoritative source exists.

IPC/UI: authenticated additive protocol command 259/event 104, major 1,
generated bindings, request/idempotency/revision/scope fields and shell-side
actor pinning are wired end-to-end. The Electron panel is behind the collapsed
`Интерфейс разработчика` menu and renders only bounded Core projection.
Protocol check, TypeScript typecheck, focused panel test 1/1 and the full
Electron regression passed: 121 files passed / 3 skipped and 549 tests passed
/ 8 skipped. Workspace Rust tests passed (Core 814/814, local-storage 283/283,
desktop-ipc 36/36, doctests 0), rustfmt, workspace Clippy, supervisor/updater check,
production bundle checks, Electron package and native-package smoke passed.
Documentation and Runtime Stall Guard gates also passed; `git diff --check`
is the final release gate.

## Plan 119 — Execution Environment Profiles v1 (2026-09-08)

Implementation commit: task-only commit on `main`; no push was performed.
The final commit hash is reported with the task result. Schema/protocol:
SQLite v93, authenticated command 260/event
105, protocol major 1. The profile envelope is bounded to 32 typed bindings
and 64 KiB records; canonical hashes, optimistic revisions, idempotency command
hashes, activation/current transactions and first-snapshot run pinning are
covered. Unsupported owner kinds produce typed `unavailable_owner` and never
silently become active.

Verification evidence:

- Core profile unit tests: 6/6; local-storage profile tests: 3/3;
  `cargo check -p evohime-core` and locked Clippy for Core/storage: PASS.
- Full Rust command `cargo test -p evohime-core -p evohime-local-storage
  -p evohime-desktop-ipc`: PASS before the final documentation-only edits;
  the profile tests were rerun after the last code changes.
- Generated protocol check, node/web TypeScript typecheck and focused panel:
  PASS, 1/1.
- Full Electron regression: 129 files passed, 1 skipped file; 572 tests
  passed, 4 skipped tests. Real-Core IPC E2E passed; source-update E2E remained
  intentionally skipped by its explicit environment flag.
- Production Electron build and production-bundle checks: PASS. Native
  package smoke: PASS.

Privacy and rollback review: only profile/snapshot/diagnostic metadata crosses
IPC; unknown profile fields are rejected, owner payloads and secrets are not
stored, and an unknown/invalid activation is not reported as success or
retried blindly. The installed client was not started, stopped, updated or
modified. `git diff --check` is the final gate before the task-only commit.

## Plan 123 — Content-Aware Context Compression v1 (2026-09-09)

Implementation: typed classifier/loss/recovery contract, deterministic bounded
compaction, explicit omission/incomplete metadata, protected diagnostic
fallback, schema 98 and renderer diagnostics projection. Existing Context
Ledger and ArtifactStore remain the source authorities.

Verification evidence: `cargo fmt --all` and `git diff --check` passed. Local
tests, builds, linters and runtime smoke tests were intentionally not run per
the task instruction; CI was not monitored. The installed client was not
touched.

## Plan 135 — Code Review Lane v1 (2026-09-09)

Implementation: Core-owned bounded target/finding/coverage/verdict contract,
transactional storage migration v104, revision/idempotency fences, stale
fingerprint reconciliation, interruption recovery, journaled runtime commands,
authenticated IPC command 263 and metadata-only Electron projection. No raw
patches, prompts, credentials or logs cross the review lane contract.

Verification evidence: static source audit and `git diff --check` only. Local
tests, builds, linters, smoke/E2E and other project checks were intentionally
not run per task instruction; CI was not monitored and push was not performed.
Installed client was not touched.

## Plan 136 — Evidence-Preserving Static Analysis Packs v1 (2026-09-09)

Implementation: bounded pack/rule registry with trust and evidence classes,
rollout modes, analyzer identity, coverage, findings, immutable baseline and
adoption/delta metadata; SQLite migration v105, idempotent revisions,
authenticated IPC 264/109 and metadata-only Electron projection. Analyzer
execution remains an explicit adapter capability; partial or unsupported scope
is never reported as clean and untrusted packs cannot enforce.

Verification evidence: static source audit and `git diff --check` only. Local
tests, builds, linters, smoke/E2E and other project checks were not run per
task instruction; CI was not monitored and push was not performed. Installed
client was not touched.

## Plan 137 — Agent Context Loadouts v1 (2026-09-09)

Implementation: Core-owned profile/entry/binding/snapshot metadata, exact and
latest revision policies, requiredness/usage modes, fail-closed health,
transactional SQLite migration v106, authenticated IPC 265/110 and
metadata-only Electron projection. Existing Memory, Knowledge, Skill, ACL and
Context Namespace authorities remain unchanged.

Verification evidence: static source audit and `git diff --check` only. Local
tests, builds, linters, smoke/E2E and other project checks were not run per
task instruction; CI was not monitored and push was not performed.

## Plan 139 — Kernel Capability Facade v1 (2026-09-09)

Implementation: snapshot-bound capability descriptors/calls, exact
version/availability revalidation, durable metadata handles, migration v108,
authenticated IPC 267/112 and metadata-only Electron projection. Facade does
not grant permissions or execute effects; existing Core owners remain the only
effect authorities.

Verification evidence: static source audit and `git diff --check` only. Local
tests, builds, linters, smoke/E2E and other project checks were not run per
task instruction; CI was not monitored and push was not performed.

## Plan 138 — Skill Source & Update Lifecycle v1 (2026-09-09)

Implementation: bounded source/install provenance, exact revision and content
hash identity, managed/vendored/workspace/imported modes, trust/update/
divergence states, migration v107, Core transitions, authenticated IPC 266/111
and metadata-only Electron projection. Diverged editable copies cannot be
silently overwritten; Skill Registry, trust and workspace mutation remain
authoritative elsewhere.

Verification evidence: static source audit and `git diff --check` only. Local
tests, builds, linters, smoke/E2E and other project checks were not run per
task instruction; CI was not monitored and push was not performed.

## Plan 127 — Remote Client Control Plane MVP (2026-09-09)

Implementation: добавлен workspace crate `evohime-remote` с bounded protocol
frame, device availability, deterministic content hash и fail-closed sequence
guard; Core получил remote connector boundary с безопасным
`Unavailable`/`offline` состоянием. Relay service, Android APK и server
installer отсутствуют в checkout и не заявляются как поставленные.

Verification evidence: `cargo fmt --all` и `git diff --check` выполнены;
локальные tests/builds/linters/smoke-tests не запускались по прямому указанию
Романа, CI не отслеживался. Установленный клиент не затрагивался.

## Plan 129 — Confidence-Gated Model Cascade MVP (2026-09-09)

Implementation: добавлен Core policy contract с bounded threshold, immutable
revision/hash и fail-closed decisions. Второй gateway и synthetic confidence
не добавлялись; отсутствие producer/route остаётся `unavailable`.

Verification evidence: `cargo fmt --all` и `git diff --check` выполнены;
локальные tests/builds/linters/smoke-tests не запускались по указанию Романа,
CI не отслеживался. Установленный клиент не затрагивался.

## Plan 130 — Task Ownership & Lease Fencing MVP (2026-09-09)

Implementation: добавлен общий Core contract `LeaseFence` для owner,
generation и deadline checks поверх существующих lease stores; stale/expired/
wrong-owner paths не допускают effect.

Verification evidence: `cargo fmt --all` и `git diff --check` выполнены;
локальные tests/builds/linters/smoke-tests не запускались по указанию Романа,
CI не отслеживался. Установленный клиент не затрагивался.

## Plan 128 — Local Inference Scheduler MVP (2026-09-09)

Implementation: добавлен bounded Core contract с revision/hash/status/priority
и typed `Unavailable` admission без versioned inference-stream adapter.
Worker execution и scheduler performance не заявляются.

Verification evidence: `cargo fmt --all` и `git diff --check` выполнены;
локальные tests/builds/linters/smoke-tests не запускались по прямому указанию
Романа, CI не отслеживался. Установленный клиент не затрагивался.

## Plan 125 — Free Provider Reliability Routing v1 (2026-09-09)

Added provider/free-state/reliability contracts and schema 100 metadata. Sparse
or stale observations remain unknown; gateway, credentials and retry ownership
are unchanged. `cargo fmt --all` and `git diff --check` passed; local tests,
builds and CI monitoring were skipped by instruction.

## Plan 126 — Design Intent Review Lane v1 (2026-09-09)

Added bounded intent/review contract and schema 101 metadata. Plan Artifact and
Architecture Snapshot ownership remains separate; missing evidence is
Unknown/NeedsReview. `cargo fmt --all` and `git diff --check` passed; local
tests/builds and CI monitoring were skipped by instruction.

## Plan 132 — Durable Background Execution Plane v1 (2026-09-09)

Implementation: Core-owned `background-execution/v1` over the existing
`automation/v1` authority, additive SQLite schema v103, bounded run snapshots,
queues with upsert/overflow admission, deterministic OneShot/Interval/Cron
fire polling, typed waits/wakeups and immutable dispatch attempts. Startup recovery
reconciles active attempts to `unknown_after_restart`; due wakeups use the
stored run generation and remain pending when a fenced transition cannot be
applied. Missing Workflow/Agent/Goal/remote/human adapter is an explicit
`runtime_adapter_unavailable` blocked outcome, never a successful effect.

IPC/UI: authenticated additive command 262/event 107 with generated Rust and
TypeScript bindings, bounded owner scope/revision/idempotency fields and a
redacted Background Execution panel under the collapsed developer interface.
Existing automation scheduler, lease/fencing, workflow and governance owners
remain authoritative. Module markers `core`, `shell-host` and `ui-bundle`
advance from `0.0.000040` to `0.0.000041`; other module versions are unchanged.

Итерационное ревью плана сначала выявило абстрактные места в queue control,
schedule fire/recovery и wait-condition wakeup. Они закрыты конкретными
`upsert_queue`, bounded overflow admission, deterministic schedule cursor/fire,
overlap handling и polling state/human conditions; дублирование существующих
automation/workflow/lease/event owners отклонено как противоречащее источнику
истины проекта.

Verification evidence: local tests, builds, linters, packaging, smoke/E2E and
runtime were not run because Roman explicitly prohibited local project checks.
Performed static checks are limited to source/proto/generated-contract review,
workflow/module-router mapping, plan-link inspection and `git diff --check`.
No CI run is claimed for the unpushed commit; after push the relevant module
workflows are expected to provide the actual gates.

## Plan 133 — Built-in Deterministic Developer Utilities v1 (2026-09-09)

Implementation: Core-owned `developer_utilities` provider in
`evohime-tool-runtime`, 9 stable tool IDs, typed manifest schemas, bounded
256 KiB input / 512 KiB output, deterministic Base64/hash/JSON/text operations
and explicit OS-CSPRNG UUID/token semantics. Existing ToolRegistry dispatch,
permission, receipt, cancellation, timeout and adaptive catalog contracts are
unchanged; no new storage, scheduler, shell, filesystem or network authority
was introduced.

Module routing: `crates/tool-runtime/**` is covered by `.github/workflows/core.yml`;
`release-versions/core.txt` advances `0.0.000041 -> 0.0.000042`. Other module
version files are unchanged. The local commit is not pushed, so the module
router and Core workflow have `UNAVAILABLE` live evidence for this exact commit.

Verification: local tests, builds, linters, packaging, smoke/E2E and runtime
were not run by explicit instruction. Static source/manifest/registry/workflow/
documentation review and `git diff --check` are the only local evidence; CI
after a future push remains the runtime gate.

## Plan 134 — Host Resource Telemetry & Pressure Guard v1 (2026-09-09)

Implementation: `evohime-core::host_resource_telemetry` provides bounded
validated metrics, explicit sensor health, freshness checks, deterministic
pressure policy and a 120-entry in-memory ring wired through
`TaskCoordinator::record_host_resource_snapshot`. No SQLite, network probe,
shell polling, privileged collector or renderer authority was introduced.

Module routing: Core sources changed, so `release-versions/core.txt` advances
from `0.0.000042` to `0.0.000043`; other module versions remain unchanged.
Because the commit is not pushed, exact-commit CI/module-router evidence is
`UNAVAILABLE`.

Verification is limited to static source/docs/workflow review and
`git diff --check`; local project tests, builds, linters, smoke/E2E and runtime
were not run by explicit instruction.

## Plan 131 — Unified Context Namespace v1 (2026-09-09)

Implementation: Core-owned bounded node/projection/view/retrieval/trace
contract, additive SQLite schema v102, optimistic revisions and durable
idempotency metadata. Runtime enforces immutable view authorization, sensitivity
ceiling, logical topology, depth/visited/token/per-level budgets, explicit-ref
priority, deterministic tie-breaks and typed degraded outcomes. Detail opening
uses `ContextDetailResolver`; no adapter is present, so absence remains visible
as `projection_generation_failed/detail_resolver_unavailable`.

IPC/UI: authenticated additive command 261/event 106 with generated Rust and
TypeScript bindings, replay-compatible event projection and redacted
metadata-only Context Namespace Explorer under the developer interface. No raw
prompt, source content, secret, hidden reasoning or renderer-computed verdict
is stored or exposed. Module release markers `core`, `shell-host` and
`ui-bundle` advance from `0.0.000039` to `0.0.000040`.

Verification evidence: the focused test and build commands were not run after
Роман запретил локальное тестирование, сборки, линтеры и smoke-тесты. Выполнены
разрешённые статические сверки: `git diff --check`, отсутствие stale links на
удалённый plan-комплект и анализ Windows workflow. Workflow уже включает
изменённые Core/storage crates, generated protocol/typecheck/build/bundle gates
и native-package jobs; remote CI result не заявляется, потому что push явно не
запрашивался.

## Plan 124 — Project Quality Contract v1 (2026-09-09)

Implemented Core quality constraints, immutable schema 99 metadata and
conservative readiness evaluation over ledger evidence. `cargo fmt --all` and
`git diff --check` passed; local tests/builds and CI monitoring were skipped by
instruction. Installed client untouched.

## Plan 120 — Grounded Research Workspace v1 (2026-09-09)

Implementation: Core research contracts, bounded structural extraction, source
revision/evidence lineage, search/fetch runner, policy gate, immutable artifact
metadata, delta derivation and restart interruption recovery. SQLite migration
95 is additive and reuses the existing knowledge collection owner. The
authenticated registry transport and Electron metadata-only projection are
wired; artifact promotion uses the existing handoff registry.

Verification evidence: `cargo fmt --all` and `git diff --check` passed. Local
tests, builds, linters and runtime smoke tests were intentionally not run per
the task instruction; CI was not monitored. The installed client was not
touched. Review found and fixed evidence/source identity, revision-hash and
immutable revision conflict paths before closure.

## Plan 121 — Local Model Performance Calibration v1 (2026-09-09)

Implementation: exact model/runtime/hardware/config/suite identity contract,
warmup/measured sample semantics, unknown telemetry, bounded aggregation,
schema 96 session/profile metadata, Core admission and metadata-only Electron
projection. The existing Local Model Runtime Manager has no versioned
inference-stream adapter in this checkout; Core therefore reports
`unavailable_adapter` and does not manufacture measured evidence or routing
changes.

Verification evidence: `cargo fmt --all` and `git diff --check` passed. Local
tests, builds, linters and runtime smoke tests were intentionally not run per
the task instruction; CI was not monitored. The installed client was not
touched.

## Plan 122 — Verification Evidence Ledger v1 (2026-09-09)

Implementation: content-oriented workspace fingerprint, typed evidence/status,
before/after compatibility, fail-closed readiness evaluation, metadata-only
schema 97 and journal persistence. Existing reconciliation snapshot verifier
remains separate; unavailable runner/consumer adapters do not produce Passed or
Ready.

Verification evidence: `cargo fmt --all` and `git diff --check` passed. Local
tests, builds, linters and runtime smoke tests were intentionally not run per
the task instruction; CI was not monitored. The installed client was not
touched.
## Plan 140 — Authorized Security Assessment Lane v1 (2026-09-09)

Implemented Core contract, schema v109 migration, authorization expiry and
scope bounds, revisioned metadata storage, fail-closed start/finding/cancel
transitions, authenticated IPC command 268/event 113 and redacted Electron
projection. No local tests, builds, linters, smoke/E2E or push were run by the
plan closure task; allowed evidence is static diff/link validation and
read-only CI/workflow/module-router inspection.

## Plan 142 — Agent Program Optimizer v1 (2026-09-09)

Implemented bounded Core contract, schema v111 migration, deterministic
metadata-only optimization verdict, idempotent storage/run pin, authenticated
IPC command 270/event 115 and redacted Electron projection. Local tests,
builds, linters, smoke/E2E and runtime were not run; exact-commit CI is
`UNAVAILABLE` until a later push.

## Ollama provider and device-aware model catalog (2026-09-11)

Fresh local evidence for the current checkout includes `cargo test
-p evohime-model-gateway`, `cargo check -p evohime-core`, and the Electron
`npm run typecheck`/focused tests after adding the Ollama provider, Core-owned
catalog/pull path, and Windows DXGI VRAM discovery. GitHub Actions evidence is
not claimed before push; the installed client was not changed.

## Ollama official runtime installer (2026-09-12)

Fresh local evidence for the current checkout includes Electron node/web
typechecks and focused provider, Ollama runtime, UI and shell-bridge tests:
73/73 tests passed. The installer path is fixed to the official Ollama URL,
streamed to a temporary file with a bounded size and Windows executable header
check, then launched without a shell; the temporary file is removed after the
installer exits. GitHub Actions evidence is not claimed before push, and the
installed EvoHime client was not changed.

## Ollama installer blocked-client fallback (2026-09-13)

Для текущего checkout `4f46d79c` выполнены Electron node/web typechecks и
focused `ollama-runtime` suite: 5/5 тестов passed. Добавлен regression-тест,
который моделирует `net::ERR_BLOCKED_BY_CLIENT`: Electron transport получает
ошибку, Node transport повторяет официальный download, после чего сохраняются
проверки redirect allowlist, bounded размера, `MZ` header и запуск installer
без shell. GitHub Actions evidence не заявляется до push; установленный клиент
не запускался и не изменялся.

## Plan 143 — Project Knowledge Notebook v1 (2026-09-09)

Implemented bounded Core notebook contract, schema v112 migration, metadata-only
revisioned storage, idempotency/run pin, authenticated IPC command 271/event
116 and redacted Electron projection. Local tests, builds, linters, smoke/E2E
and runtime were not run; exact-commit CI is `UNAVAILABLE` until push.

## Plan 145 — Git Remote Publication Protocol v1 (2026-09-09)

Implemented bounded publication intent, schema v113, idempotent metadata
storage, typed transport-unavailable result, authenticated IPC 272/117 and
redacted Electron projection. Local tests/builds/linters/smoke/E2E/runtime
were not run; exact-commit CI is `UNAVAILABLE` until push.

## Plan 146 — Voice Input & Dictation v1 (2026-09-09)

Implemented bounded dictation profile, schema v114, idempotent metadata
storage, typed listener-unavailable result, authenticated IPC 273/118 and
redacted Electron projection. Local tests/builds/linters/smoke/E2E/runtime
were not run; exact-commit CI is `UNAVAILABLE` until push.
## Plan 141 — Runtime Service Graph v1 (2026-09-09)

Implemented Core contract, schema v110 migration, bounded validation,
revisioned metadata storage, active-revision pinning, authenticated IPC command
269/event 114 and redacted Electron projection. Local tests, builds, linters,
smoke/E2E and runtime were prohibited and not run; the local commit is not
published, so exact-commit CI evidence is `UNAVAILABLE` until a later push.

## Plan 147 — Offline Experience Consolidation Cycle v1 (2026-09-09)

Implemented bounded cycle contract, schema v115, idempotent metadata storage,
offline metadata-only verdict, authenticated IPC 274/119 and redacted Electron
projection. Local tests/builds/linters/smoke/E2E/runtime were not run;
exact-commit CI is `UNAVAILABLE` until push.
## Plan 148 — Deterministic Review Execution Plan

Source modules: `core`, `shell-host`, `ui-bundle`; CI evidence unavailable
before the explicitly forbidden push. Local tests/builds/linters were not run.
## Plans 149–167 — Core capability contract batch

Source module: `core` (и его local-storage schema boundary); patch version
маршрутизирован только для `core`. CI evidence недоступен до push, который
запрещён задачей; локальные tests/builds/linters/smoke не запускались.

## Plan 168 — Hardware Fit Evidence Catalog (exact-commit evidence)

Изменены source paths `crates/evohime-core`, `crates/evohime-local-storage`,
`crates/desktop-ipc`, Electron main/renderer и `release-versions/core.txt`.
Локально PASS: Core unit contract tests 5/5, storage regressions 2/2 и
атомарная migration regression,
`cargo check -p evohime-core --locked`, `npm run check:protocol` и
`npm run typecheck`; Electron unit test UNAVAILABLE из-за Node 20 вместо
требуемого Node 22. Exact-commit `0ebdde23` PASS: module router
`34878668073`, Core `34878724254`, compatible release manifest `34881572843`;
UI/shell-host tests, build, package и publication для исходного task commit
`b77bb00a` прошли (`34876365464`, `34876370453`).

## Plan 169 — Agent Client Protocol Bridge (exact-commit evidence)

Current source changes add typed ACP metadata, schema v169, authenticated IPC
277/122 and redacted Electron projection. The task-only implementation commit
`24853ae9` initially exposed a non-idempotent v169 migration on Windows; the
follow-up fix commit `e65b9da7` made column installation conditional and added
a regression test. For `e65b9da7`, module router `34890711685`, Core module
`34890773504` (Windows tests, clippy, release build and publication) and
compatible release manifest `34893277334` all passed. UI and shell-host had
already passed for the implementation commit (`34886520319`, `34886522460`);
the follow-up changed only local-storage/Core migration handling.

## Plan 170 — Multi-Reviewer Ensemble & Adjudication

Local verification passed: `cargo check --locked -p evohime-core
-p evohime-local-storage`, Core clippy with `-D warnings`, storage library
tests 391/391, `npm run check:protocol`, `npm run typecheck` and
`git diff --check`. Electron unit tests require Node 22 and were unavailable
under the current Node 20 runtime. Exact-commit `e64eff14` GitHub Actions PASS:
Core `34901485643` (Windows tests, clippy, release build and publication),
module router `34901436796`, compatible release manifest `34904053471`.

## Plan 171 — Language Intelligence Runtime

Local verification passed: `cargo check --locked -p evohime-core
-p evohime-local-storage`, Core clippy with `-D warnings`, focused Core tests
2/2, storage test 1/1, `npm run check:protocol`, `npm run typecheck` and
`git diff --check`. Electron unit tests require Node 22 and were unavailable
under the current Node 20 runtime.
Exact-commit `ed879822` GitHub Actions PASS: Core `34905875176`, shell-host
`34905873117`, UI bundle `34905877063`, module router `34905820570` and
compatible release manifest `34908038913`.

## Plan 172 — Self-healing updater и recovery

Local PASS: updater unit tests, clippy, Electron typecheck, protocol check и
`git diff --check`. Contract evidence includes atomic bounded recovery journal,
last-known-good updater fallback slot, PE/size/SHA validation, headless launch
preflight and redacted recovery status projection. Follow-up `a1561ba6`
adds fallback hash validation, bounded download retry, updater UI crash-loop
guard and recovery-slot package smoke. Exact-commit GitHub Actions PASS:
updater `34910315890`, UI bundle `34910317294`, shell-host `34910314115`,
module router `34910263599`, compatible release manifest `34910682285`.
Полный Windows workflow `34912288572` PASS: real-Core IPC E2E, Electron
bundles и bundle security, native package, acceptance matrix, единственный
installer, install/upgrade, rollback, staged rebuild, выборочный UI apply и
публикация fixed release.

## Updater file-lock hardening (2026-09-17)

После фактического отказа Windows при замене Electron DLL transaction worker
усилен: перед tree-transaction он перечисляет все существующие файлы дерева и
ждёт доступности на запись, а copy/rollback retry ограничен 120 секундами.
Регрессионный сценарий с удерживаемой DLL и остальные focused tests прошли:
`cargo test --locked -p evohime-updater` — 33 библиотечных и 3 бинарных теста.
Также прошли rustfmt check и `git diff --check`. CI и публикация нового
transaction release на момент записи ещё не запускались; установленная копия
клиента не изменялась. Добавлен двухфазный updater bootstrap: повышение
minimum updater сначала доставляет только новый update-agent, который до
mixed apply заменяет существующий transaction worker проверенным артефактом.
Для этого опубликован `module-updater-v0.0.000097`; exact-commit CI updater
`35195071508` завершён успешно (tests, clippy и release build), а compatible
manifest workflow `35195391877` также завершён успешно. Manifest содержит
`minimum_version: 0.0.000097` и `update_first: true`.

## Selected module file-lock follow-up (2026-09-17)

После повторного отказа на `chrome_100_percent.pak` выборочный native apply
получил тот же `wait_pid`/writable preflight, что и mixed apply. Основное
packaged-приложение теперь закрывается через штатный update-quit path перед
передачей файлов transaction worker. Изменены releases `transaction` и
`shell-host`; локальные focused checks и публикация этих module releases
ожидают push.

## UI archive bounds and atomic staging follow-up (2026-09-20)

Component downloader теперь отвергает `ui-bundle` больше 128 MiB до загрузки,
проверяет количество файлов и declared uncompressed size до декомпрессии,
распаковывает только в уникальное временное дерево и публикует его после
получения `index.html`. Ошибка пути, лимита или записи удаляет временное дерево
и сохраняет предыдущий UI bundle.

Локальное evidence: `tests/release-installer.test.ts` — 8/8, включая отказ до
скачивания oversized archive и сохранение предыдущего bundle при unsafe path;
`npm run typecheck` — PASS; `git diff --check` — PASS. Изменены source paths
`desktop/evohime-electron/src/main/update/**`, поэтому повышены `shell-host`
и `updater`; exact-commit CI и публикация module releases будут доступны после
следующего планового push.

## Component manifest collision follow-up (2026-09-20)

Updater теперь отвергает дублирующиеся component IDs, artifact names и
destination paths до загрузки байтов. Выбранный список также отвергает повторный
ID, чтобы не допускать неоднозначного выбора и повторной загрузки одного
компонента. Regression coverage включает все три типа коллизий и duplicate
selection; focused release-installer suite, typecheck и diff check выполняются
перед task-only commit.

## Module release pagination follow-up (2026-09-20)

Выбор module release теперь следует только по same-origin `Link: rel="next"`
страницам GitHub API и ограничен десятью страницами. Некорректная или внешняя
pagination link отвергается, а не используется для сетевого запроса. Regression
test подтверждает выбор релиза со второй страницы; локальный focused suite
проверяет также прежние сценарии malformed tag и digest mismatch.

## Module release identity follow-up (2026-09-20)

Updater теперь связывает semver в `module-<id>-v<version>` tag с версией
module manifest и отвергает рассинхрон до загрузки бинарника. Regression test
проверяет, что при mismatch выполняются только запросы release и manifest.

## Stable module release selection follow-up (2026-09-20)

Выбор module release теперь исключает GitHub draft и prerelease записи даже при
валидном module tag и большей semver; в stable update участвуют только обычные
релизы с корректным `module-<id>-v<version>` tag.

## Bounded manifest streaming follow-up (2026-09-20)

Installer, component и module manifest-ы теперь читаются потоково с лимитом
64 KiB до JSON-парсинга; `content-length` проверяется заранее, а oversized body
отменяется до загрузки следующего артефакта. Regression test подтверждает, что
module artifact не запрашивается после превышения лимита.

## Collision-resistant updater staging follow-up (2026-09-20)

Временные archive extraction и download paths теперь получают UUID и создаются
с `open(..., 'wx')`; параллельные операции не могут молча перезаписать чужой
staging-файл. Failure-path regression дополнительно проверяет удаление `.part`
после неверного digest.

## Trace diagnostic fallback follow-up (2026-09-20)

Conversation-bound `task.failed` теперь сохраняет bounded `error_code`, `source`
и `operation` даже при malformed или oversized исходном payload. В таких случаях
используется deterministic fallback `task_failed/core/task.execute`; raw payload
не пересекает IPC projection boundary. Core regression coverage включает оба
failure-path сценария.

Renderer дополнительно проверяет legacy `task.failed` payload перед показом и
Markdown-экспортом: fallback `task_failed/core/task.execute` исключает URL,
prompt и secrets даже при старом или некорректном событии.

Updater path routing дополнительно использует Windows-специфичную join-семантику
для native worker, relaunch и health-file аргументов; это сохраняет `\\` в
контракте Windows независимо от host OS, с regression coverage в
`module-update-service.test.ts`.

## Core module routing path correction (2026-09-20)

Core workflow и `module-release.ps1` теперь используют реальные workspace paths
`crates/model-gateway` и `crates/permissions`; прежние `crates/evohime-*`
пути не существовали и могли пропустить provider/permission изменения мимо
Core release gate. Router smoke contract закрепляет оба пути и отвергает stale
варианты. Это CI/routing-only изменение, поэтому module version не повышалась.

## Bounded provider model catalog follow-up (2026-09-20)

OpenAI-compatible и Ollama model catalog responses теперь читаются потоково с
лимитом 512 KiB и 2048 entries, ограничивают model ID 256 символами, имеют
bounded timeout и не включают HTTP response body в provider error. Regression
coverage в `evohime-model-gateway` проверяет сортировку/deduplication, size и
count limits и отсутствие provider body/secret в ошибке. Source module `core`
повышен с `0.0.000254` до `0.0.000255`.

Conversation-bound failure projection now classifies a blocked Ollama installer
as `operation=ollama.download` while retaining only safe diagnostic fields;
the source module `core` is `0.0.000256` (from `0.0.000255`).

## Safe model-catalog error projection (2026-09-20)

Ollama pull failures no longer read or return the provider's HTTP body, and
streamed `error` messages are collapsed to the bounded `Ollama pull failed`
code. Regression fixtures cover HTTP and stream failures containing URLs and
token-like text; the Core source module is now `0.0.000258`.

LiteRouter and OpenAI Responses chat failures no longer return provider HTTP
bodies or streamed Responses error messages. LiteRouter reads only a bounded
prefix internally for rate-limit classification and returns status plus a safe
failure class; regression fixtures confirm URLs and token-like text stay out
of `ProviderError`. The Core source module is now `0.0.000259`.

The shared Core `ProviderProfile` validator now bounds identity, transport,
endpoint, region and credential-reference metadata, requires an HTTP(S)
endpoint without query/fragment/userinfo, and requires a hexadecimal content
hash. Secret-like credential bindings and oversized values fail closed before
serialization or routing metadata can consume them. Contract tests cover
bounded valid metadata, endpoint/query and binding rejection, and hash format;
the Core source module is now `0.0.000260`.

Reliability snapshots now use bounded provider/model identifiers, finite
non-negative latency metrics with a 24-hour ceiling, ordered p50/p95 values,
and a class that must match deterministic classification. Invalid metrics,
unbounded identifiers and stale class claims fail closed; Core contract tests
cover sparse valid snapshots and each rejection family. The Core source
module is now `0.0.000261`.

The Core resilience policy now validates `ModelProfileRef` provider/model
identifiers and capability names as bounded metadata, rejects non-hex profile
hashes, and applies the same capability bound to policy requirements. URL,
prompt-like and malformed hash fixtures fail closed before compatibility or
fallback selection; the Core source module is now `0.0.000262`.

Structured-response provider failures now cross the model-gateway boundary as
stable `provider_configuration`, `provider_http`, `provider_api` or
`provider_stream` codes instead of serialized provider diagnostics. Regression
coverage feeds URL-, body- and stream-like raw strings through every branch and
confirms that only the safe code is retained; the Core source module is now
`0.0.000263`.

Structured-response contract metadata now accepts only bounded identifier
tokens and validates non-empty hashes as 64-character hexadecimal values
before replay or execution. URL-like contract IDs and malformed hashes are
covered by focused regression tests; the Core source module is now
`0.0.000264`.

The renderer routing-trace parser now projects only bounded safe identifiers,
reason codes, candidate metadata and known actions. Oversized candidate lists,
URL/prompt-like identifiers and unknown action values fail closed; unknown-route
fallbacks no longer copy raw trace IDs into the UI. Regression tests cover
these cases; the UI bundle is now `0.0.000087`.

Pending routing-approval metadata now uses the same bounded trace/run token
validation and accepts only non-negative safe-integer expiry timestamps. URL-like
IDs and fractional expiry values fail closed in renderer tests; the UI bundle is
now `0.0.000088`.

The Core `model.catalog` IPC projection no longer serializes provider error
strings. Network, timeout, configuration, response-size, entry-count and
stream failures become bounded error codes; Ollama hardware discovery failures
use the same safe projection. The Ollama model panel accepts only those codes,
maps them to Russian user-facing messages, and falls back to a generic message
for old or unknown events, so URLs, query tokens and provider diagnostics are
not rendered from replayed history. Source modules are now `core 0.0.000257`
and `ui-bundle 0.0.000080`.

The shared renderer catalog-error projection is also used by plan review. Its
catalog failure notice sanitizes old replayed raw strings before rendering and
maps only the bounded Core codes to user-facing text; the UI bundle is now
`0.0.000081`.

Support bundle assembly now reads bounded tails from the supplied shell, Core
and Supervisor log paths instead of serializing the paths themselves. Structured
JSONL lines use the same sensitive-field redaction as event payloads, while the
safe `shell.ollama_download_fallback` event name, `error_code`, source and
operation remain available for confirmation. The shell-host module is now
`0.0.000095`.

Support bundle terminal failures now use the same bounded diagnostic projection
as the trace (`error_code`, `source`, `operation`) and omit the raw `error`,
prompt and secret fields. The shell-host module is now `0.0.000096`.

The support-bundle redaction report now exposes an explicit boolean marker for
whether `shell.ollama_download_fallback` was observed in the bounded logs,
separate from generic task failure evidence. The shell-host module is now
`0.0.000097`.

Fallback evidence is now confirmed only when a bounded structured log line has
`event`, `eventType` or `event_type` exactly equal to
`shell.ollama_download_fallback`; marker-like text in arbitrary fields no longer
produces a false positive. A negative regression fixture covers that case; the
shell-host module is now `0.0.000098`.

Trace rendering and export now apply the same redaction boundary to ordinary
event payloads as to legacy `task.failed` events: sensitive JSON fields become
`[REDACTED]`, URLs become `[URL]`, and the main-process export guard rejects
unsafe content supplied by an old or untrusted renderer. The UI bundle is now
`0.0.000082`.

Malformed non-terminal trace payloads now fail closed to `[REDACTED]` instead
of being copied into the saved Markdown, covering raw prompt-like text that
cannot be safely parsed. The UI bundle is now `0.0.000083`.

Plan review failure notices now classify raw Core error text into bounded
user-facing messages (timeout, rejected credentials, transport block,
configuration or generic provider failure), so URLs and token-bearing details
cannot be rendered in the review screen. The UI bundle is now `0.0.000084`.

Reviewer-specific errors in completed plan-review results use the same bounded
classification before rendering, so a failed reviewer cannot reintroduce raw
provider diagnostics through the result history. The UI bundle is now
`0.0.000085`.

Trace URL rejection now covers `http(s)`, `ws(s)`, `file` and `ftp` schemes
consistently in renderer redaction and the main-process export boundary. The UI
bundle is now `0.0.000086`.

## Trace reason redaction follow-up (2026-09-20)

Trace UI/export now normalizes the connection `reason` to the same bounded
diagnostic vocabulary before rendering or writing Markdown. A raw URL or
transport message can no longer enter the saved trace header; the UI bundle
patch is `0.0.000079` (from `0.0.000078`).

## Ollama probe response bound (2026-09-20)

The shell-side Ollama readiness probe now reads the response as a bounded
stream and rejects payloads above 16 KiB before JSON parsing. This closes an
unbounded diagnostic-response allocation path; `shell-host` is `0.0.000089`
(from `0.0.000088`).

Install failures from the Ollama shell service also use bounded user-facing
error classes; raw transport messages, URLs and query tokens are not exposed
in status text. `shell-host` is now `0.0.000090` (from `0.0.000089`).

The local Ollama version projection also accepts only a bounded version token;
unsafe strings are treated as an unknown version instead of being rendered.
`shell-host` is now `0.0.000091` (from `0.0.000090`).

The main-process `trace.export` boundary now rejects legacy or forged
`task.failed` sections containing URLs or sensitive prompt/credential fields;
safe renderer-generated traces continue to save normally. `shell-host` is now
`0.0.000092` (from `0.0.000091`).

Shell diagnostics now redact URLs and prompt-shaped fields consistently; support
bundle event payloads are parsed before redaction and malformed payloads are
omitted rather than copied as raw text. `shell-host` is now `0.0.000093` (from
`0.0.000092`).

Support bundle assembly now includes bounded excerpts from the current shell,
Core and Supervisor logs plus one rotated shell generation, preserving the
`shell.ollama_download_fallback` evidence path when the current file rotated.
`shell-host` is now `0.0.000094` (from `0.0.000093`).

## Атомарный journal, история чата и подготовленные SQLite connections (2026-09-16)

Локальная серия `42e575a0` → `3f5de640` закрывает пять связанных исправлений:

- Core записывает основной event journal, conversation history и
  `conversation.event` delivery в одной SQLite-транзакции; regression-тест
  вводит отказ после primary insert, переоткрывает базу и проверяет отсутствие
  частичной проекции и успешную повторную запись.
- Renderer разделяет загруженную историю и live-поток, ограничивает только
  live-буфер, сохраняет окно чтения и обрабатывает только новые события через
  cursors и индексы conversation event IDs; Markdown и изменяемое transcript
  сообщение мемоизированы по стабильным входам с сохранённым DOMPurify.
- Startup `EventJournal::open` выполняет migration/installers, а workspace RAG
  использует bounded pool через `LocalDatabase::open_prepared`; restore
  инвалидирует старые pool connections.

Затронуты модули `core` и `ui-bundle`: `core` повышен с `0.0.000250` до
`0.0.000251`, `ui-bundle` — с `0.0.000068` до `0.0.000071`. В checkout
добавлены regression-контракты Core/storage и Electron renderer. Локальные
tests, builds, linters, smoke/E2E и runtime в этом plan-implementation маршруте
не запускались; `git diff --check` выполнен успешно. Exact-commit CI для
`3f5de640` недоступен до push (`UNAVAILABLE`); после push module-router должен
увидеть `core` и `ui-bundle` по их version files и dispatch-ить соответствующие
workflow. Установленный клиент не изменялся.

## Durable safe failure projection (2026-09-20)

Core теперь применяет одну bounded failure projection до записи durable
conversation history: `assistant_message_failed` и `task_failed` сохраняют
только `error_code`, `source` и `operation`. Raw error, URL, prompt и секреты
не проходят в renderer payload даже при повторном чтении истории; malformed и
unsafe metadata получают deterministic fallback. IPC использует тот же helper,
а renderer показывает `error_code` вместо удалённого raw `error`.

Основной durable event journal теперь также сериализует `task.failed` только
как `task_id`, `error_code`, `source` и `operation`; regression fixture с URL,
prompt и token-like текстом проверяет, что эти значения не попадают в replay.
Transcript и recovery projection не используют raw `error` даже для legacy/live
payload без safe code. Core patch повышен с `0.0.000267` до `0.0.000268`, UI
bundle — с `0.0.000089` до `0.0.000090`.

## Free-access evidence foundation (2026-09-20)

Stage 174.1 now has a bounded Core contract for scoped empirical evidence:
advertised and observed access are separate, activation and allowance kind are
typed, credit units are not converted, limits carry scope/source, and expiry or
invalidation cannot satisfy a future strict `FreeOnly` gate. The new SQLite
schema v172 stores only one metadata snapshot per provider/model/
credential-binding/region scope with a monotonic revision fence. Storage tests
cover idempotency, revision gaps, scope separation and rejection of raw
provider response/prompt/secret-like material. Probe, routing, IPC and UI work
remain explicitly active in stages 174.2–174.4. Core patch is now
`0.0.000269` from `0.0.000268`.

## Cloud provider profile contract (2026-09-20)

Core patch повышен с `0.0.000269` до `0.0.000270`. `ProviderProfile` получил
version/revision/hash provenance, отдельные typed provider family и transport,
а `ProviderModelDescriptor` адаптирует существующий gateway
`ModelCatalogEntry` без второго catalog owner. Built-in metadata ограничен
восемью provider identities; credential binding остаётся opaque, capability,
privacy и usage без источника остаются `Unknown`, raw catalog body и arbitrary
endpoint из catalog payload не принимаются.

Локально пройдены `cargo test --locked -p evohime-core
free_provider_reliability_routing --no-fail-fast` (10 тестов),
`cargo test --locked -p evohime-model-gateway --no-fail-fast` (95 тестов),
`cargo clippy --locked -p evohime-core --all-targets -- -D warnings`,
`cargo fmt --all` и `git diff --check`. Discovery, persistence, runtime route
wiring, IPC/UI и CI evidence для этого среза ещё не заявляются; установленный
клиент не изменялся.

## Provider profile/catalog metadata storage (2026-09-20)

Core patch повышен с `0.0.000270` до `0.0.000271`; local-storage schema
поднята с v172 до v173. Один существующий transactional store сохраняет
атомарную пару profile/catalog по provider, opaque credential binding и
region, принимает только следующую revision, ограничивает 256 snapshot rows,
2048 catalog entries и bounded JSON. Profile endpoint разрешён только как
validated trusted metadata; URL, raw response, prompt, headers и secret-like
материал из catalog snapshot отклоняются до SQL. Backup-before-migrate и
recovery остаются общим `LocalDatabase` путём.

Пройдены `cargo test --locked -p evohime-local-storage
provider_profile_catalog_store --no-fail-fast` (3 теста), migration-группа
local-storage (15 тестов), Core contract tests (11 тестов), clippy Core и
local-storage с `-D warnings`, rustfmt и `git diff --check`. Runtime discovery,
route preflight, IPC/UI и CI evidence ещё не заявляются; установленный клиент
не изменялся.

## Bounded provider catalog lifecycle contract (2026-09-20)

Core patch повышен с `0.0.000271` до `0.0.000272`. `ProviderCatalogSnapshot`
разделяет fresh/stale/unavailable/credential-rejected/discovery-unsupported
состояния, безопасно классифицирует gateway errors, deterministic dedup-ит
`ModelCatalogEntry` и запрещает expired/stale/failed snapshot в
`route_eligible_at`; raw provider error text в snapshot не сохраняется.

Пройдены Core contract tests (13 тестов), `cargo clippy --locked -p
evohime-core --all-targets -- -D warnings`, rustfmt и `git diff --check`.
Live fetch/cache/recovery wiring, route preflight, IPC/UI и CI evidence ещё не
заявляются; установленный клиент не изменялся.

## Provider catalog snapshot runtime publication (2026-09-20)

Core patch повышен с `0.0.000272` до `0.0.000273`. `model.catalog` IPC refresh
теперь адаптирует configured route в redacted `ProviderProfile`, сохраняет
success/failure `ProviderCatalogSnapshot` в существующий v173 store и
классифицирует ошибки до записи. Catalog contents остаются bounded model IDs и
limits; API keys и raw provider errors не входят в profile, snapshot или
storage warning.

Пройдены Core contract tests (14 тестов), `cargo clippy --locked -p
evohime-core --all-targets -- -D warnings`, rustfmt и `git diff --check`.
Startup recovery-read, route preflight, authenticated IPC projection и CI
evidence ещё не заявляются; установленный клиент не изменялся.

## Provider catalog snapshot recovery metadata (2026-09-20)

Core patch повышен с `0.0.000273` до `0.0.000274`; local-storage schema
поднята с v173 до v174. Snapshot row теперь сохраняет bounded lifecycle state,
`observed_at_ms`, `expires_at_ms` и allow-listed `failure_code`. Additive
migration v174 обновляет существующие v173 таблицы и остаётся безопасной для
fresh installs, где v173 installer уже создал эти колонки; старые observation
timestamps выводятся из bounded `updated_at_ms`. Core read-back валидирует profile scope/hash,
descriptors, lifecycle consistency и typed failure до восстановления snapshot.
Raw provider text, URL, prompt и secrets по-прежнему не входят в запись.

Пройдены storage provider-profile tests, migration tests, Core contract tests,
`cargo check --locked -p evohime-core -p evohime-local-storage`, rustfmt и
`git diff --check`. Полный startup recovery hydration, route preflight,
authenticated IPC projection и CI evidence ещё не заявляются; установленный
клиент не изменялся.

## Provider catalog stale fallback (2026-09-20)

Core patch повышен с `0.0.000274` до `0.0.000275`. Временная ошибка
catalog refresh больше не затирает последний bounded catalog пустым результатом:
при network/timeout/rate-limit snapshot сохраняется как `Stale` с typed failure,
его model IDs/limits доступны для безопасного UI fallback, а
`route_eligible_at` остаётся false. Credential rejection и unsupported discovery
не используют stale cache.

Пройдены Core contract tests (16 тестов), `cargo check --locked -p
evohime-core -p evohime-local-storage`, `cargo clippy --locked -p evohime-core
--all-targets -- -D warnings`, rustfmt и `git diff --check`. Startup recovery
hydration, route preflight, authenticated IPC projection и CI evidence ещё не
заявляются; установленный клиент не изменялся.

## Ollama fallback evidence in support diagnostics (2026-09-20)

Shell-host patch повышен с `0.0.000098` до `0.0.000099`. Redacted support
bundle теперь отдельно пишет в issue draft, был ли структурированный вызов
`shell.ollama_download_fallback`; URL, prompt и secret-like поля по-прежнему
отбрасываются, а marker дополнительно остаётся в `redaction-report.json`.

Пройдены focused Electron tests diagnostics/support bundle, Ollama runtime и
TracePanel (24 теста), включая положительное и отрицательное подтверждение
marker. CI evidence для локального коммита ещё не заявляется; установленный
клиент не изменялся.

## Trace compatibility aliases (2026-09-20)

UI-bundle patch повышен с `0.0.000090` до `0.0.000091`. TracePanel принимает
безопасные legacy-имена `error_source`, `operation_name` и `tool_name`, но
отображает и экспортирует только канонические `source` и `operation`; raw
payload, URL, prompt и secrets не восстанавливаются.

Focused TracePanel, Ollama runtime и diagnostics/support bundle tests: 25
тестов passed. CI evidence для локального коммита ещё не заявляется;
установленный клиент не изменялся.

## Provider route preflight before dispatch (2026-09-20)

Core patch повышен с `0.0.000276` до `0.0.000277`. ModelGateway получил
Core-owned `RoutePreflight` hook и вызывает его после policy selection, но до
`chat_with_tools_for_route`; отказ фиксируется как bounded routing attempt и
позволяет перейти к следующему fallback route. Core adapter проверяет
configured credential, profile scope, lifecycle и свежесть известного catalog
snapshot, а также наличие выбранной модели. Stale/expired/failed snapshots не
получают prompt; отсутствие snapshot трактуется только как `unobserved` для
совместимости первого запуска до первой catalog discovery.

Пройдены Gateway test `gateway_runs_route_preflight_before_provider_dispatch`
и Core test `route_preflight_rejects_known_stale_catalog_before_provider_dispatch`,
`cargo fmt --all`, ранее прошедшие Core/Gateway checks и `git diff --check`.
CI evidence для локального коммита ещё не заявляется; установленный клиент не
изменялся.

## Provider catalog startup recovery hydration (2026-09-20)

Core patch повышен с `0.0.000275` до `0.0.000276`. Перед IPC startup Core
перечитывает только snapshots настроенных routes из существующего v174 store,
повторно проверяет profile scope/content hash и lifecycle, а затем помещает
валидные rows в bounded process-local cache. После перезапуска временная
ошибка catalog refresh использует этот cache для stale UI fallback и создаёт
следующую durable revision; stale snapshot по-прежнему не проходит
`route_eligible_at`. Невалидные, чужие или несовместимые rows игнорируются
без raw endpoint, prompt, credential или provider error в логах.

Пройдены `cargo check --locked -p evohime-core -p evohime-local-storage`,
focused Core test `hydrates_configured_catalog_and_uses_it_after_refresh_failure`
(1 тест), rustfmt и `git diff --check`. Route preflight, authenticated IPC/UI
projection и CI evidence для локального коммита ещё не заявляются;
установленный клиент не изменялся.

## Provider catalog authenticated UI projection (2026-09-20)

Core patch повышен с `0.0.000277` до `0.0.000278`, UI-bundle — с
`0.0.000091` до `0.0.000092`. Совместимый authenticated `model.catalog`
event теперь содержит bounded `provider_catalog`: safe provider identity,
credential status, catalog state/revision/expiry/failure code, eligibility,
limits и capability/privacy/usage/lifecycle metadata. URL, opaque credential
binding, prompt, headers и raw provider error туда не попадают. ModelPicker и
ProviderForm отображают Core-owned stale/fresh/credential status и не получают
новый renderer-owned catalog.

Пройдены Core projection/recovery test, Core clippy с `-D warnings`,
Electron ModelPicker/ProviderForm tests (16 тестов), Electron typecheck,
rustfmt и `git diff --check`. CI evidence для локального коммита ещё не
заявляется; установленный клиент не изменялся.

## Typed provider model-not-found outcome (2026-09-20)

Catalog discovery теперь различает HTTP 404/`model not found` и protocol drift:
Core хранит только bounded `model_not_found`, а `model.catalog` использует
`catalog_model_not_found`; provider response body, URL и credentials не входят в
projection. Core patch повышен `0.0.000278 -> 0.0.000279`.

Проверки: Core catalog classification и IPC-safe error-code tests; CI evidence
для локального коммита ещё не заявляется.

## Typed model-not-found status in provider UI (2026-09-20)

ModelPicker и ProviderForm читают только bounded `failure_code` из Core-owned
`provider_catalog` projection. Для `model_not_found` они показывают понятный
статус и не выводят provider response details. UI patch повышен
`0.0.000095 -> 0.0.000096`.

Проверки: focused ModelPicker/ProviderForm Vitest tests и Electron typecheck;
CI evidence для локального коммита ещё не заявляется.

Storage regression: `model_not_found` добавлен в allow-list failure codes
`evohime-local-storage`, а Core patch повышен `0.0.000279 -> 0.0.000280`.
Focused Core storage round-trip и local-storage provider-catalog tests проходят;
CI evidence для локального коммита ещё не заявляется.

## Built-in provider identity wiring (2026-09-20)

Core route adaptation теперь сопоставляет только exact trusted endpoints
восьми built-in profiles с их provider identity/family, сохраняя общий
OpenAI-compatible transport. Произвольный compatible endpoint остаётся generic
OpenAI; отдельный provider client и секреты не добавляются. Core patch повышен
`0.0.000280 -> 0.0.000281`.

Проверка: Core regression test для всех восьми endpoints и `git diff --check`;
CI evidence для локального коммита ещё не заявляется.

## Core-owned model eligibility status (2026-09-20)

ModelPicker отображает bounded `configured_model_eligible=false` из
`provider_catalog` отдельным статусом и не принимает это решение в renderer.
UI patch повышен `0.0.000096 -> 0.0.000097`.

Проверки: focused ModelPicker Vitest tests и Electron typecheck;
CI evidence для локального коммита ещё не заявляется.

## Tri-state provider model eligibility (2026-09-20)

Core теперь сериализует `configured_model_eligible=null` до первого catalog
observation и `false` только для известного неeligible snapshot; это сохраняет
разницу между `unobserved` и fail-closed catalog state. Core patch повышен
`0.0.000281 -> 0.0.000282`.

Проверка: provider-catalog projection regression до/после startup hydration;
CI evidence для локального коммита ещё не заявляется.

## Typed missing-model route preflight (2026-09-20)

Fresh catalog без выбранной модели и unavailable snapshot с
`model_not_found` теперь дают bounded `provider_model_not_found` непосредственно
перед provider dispatch; общий outage code сохраняется для остальных ошибок.
Core patch повышен `0.0.000282 -> 0.0.000283`.

Проверка: Core route-preflight regression для stale и missing-model states;
CI evidence для локального коммита ещё не заявляется.

TTL regression: expired `Fresh` snapshot теперь даёт bounded
`provider_catalog_expired`, не маскируясь под missing model. Core patch повышен
`0.0.000283 -> 0.0.000284`.
### 2026-09-20 — task.failed audit redaction

- Координатор теперь записывает в durable audit для `task.failed` только
  `error_code`, `source` и `operation`, используя тот же bounded projection,
  что и conversation trace; исходный error text больше не сохраняется в audit.
- Локальное evidence: Core unit test
  `task_failed_event_appends_a_failure_audit_record` подтверждает отсутствие
  поля `error` и наличие трёх безопасных полей. GitHub CI для этого локального
  коммита ещё не запускался.

## Expired provider catalog projection (2026-09-20)

Core authenticated `model.catalog` projection теперь переводит уже истёкший
`Fresh` snapshot в bounded state `expired`; ModelPicker показывает, что маршрут
временно отключён, вместо misleading `Каталог актуален`. Route preflight
по-прежнему использует отдельный `provider_catalog_expired` error code.

Проверки: Core provider-catalog projection regression, ModelPicker Vitest и
Electron typecheck; GitHub CI для локального коммита ещё не запускался.

## Catalog 404 classification (2026-09-20)

Catalog discovery теперь не называет HTTP 404 от `/models` отсутствующей
выбранной моделью: этот запрос не содержит model id, поэтому 404 получает
bounded `discovery_unsupported`. Только явный `model not found` остаётся
`model_not_found`.

Проверка: Core classification regression test; GitHub CI для локального
коммита ещё не запускался.

## Core-owned model capability display (2026-09-20)

ModelPicker больше не фильтрует catalog по hardcoded provider/model names.
Он сортирует только по model id, сохраняет все модели видимыми и показывает
capability/limits/privacy hint из bounded `provider_catalog.models`; отсутствие
descriptor или capability остаётся явным `не подтверждён Core`.

Проверки: ModelPicker и model-capabilities Vitest tests, Electron typecheck и
`git diff --check`; GitHub CI для локального коммита ещё не запускался.

## CI regression fixes (2026-09-20)

Исторический workflow для SHA `30afabd6` выявил два FAIL: Core test target не
мог вызвать startup hydration из `main.rs` из-за `pub(crate)`, а полный UI
suite сохранял старое ожидание raw `task.failed` error text. Метод hydration
сделан публичным для package binary target, UI expectation переведён на
безопасный `error_code`. Новый CI run для исправляющего коммита должен
подтвердить оба gate; старый FAIL не считается evidence успеха.

Уже запущенный workflow для `c30b437c` дополнительно выявил compile FAIL в
route-preflight wiring: `ModelGateway` перемещался в eager `unwrap_or` closure
и использовался повторно. Исправление переведено на явный `match`; следующий
CI run должен подтвердить Core compile/test gate. Router FAIL был следствием
этого module failure, а не отдельным provider/runtime failure.

## CI acceptance matrix for `7640bba0` (2026-09-20)

| Workflow | Trigger/path | Relevant SHA | Result |
|---|---|---|---|
| `core module` `35503169901` | `crates/evohime-core/**`, `release-versions/core.txt` | `7640bba0` | PASS: format, all Core package tests, clippy, release build, artifact |
| Core module release | `35503169901` publish job | `7640bba0` | PASS: `module-core-v0.0.000289` опубликован |
| `ui-bundle module` `35502737772` | UI paths from preceding UI commit | `c30b437c` | PASS: protocol, typecheck, full npm test, build/package |
| `shell-host module` `35502735145` | shell paths from preceding UI commit | `c30b437c` | PASS: protocol, typecheck, full npm test, build/package |
| `module router` `35503145176` | push `main` | `7640bba0` | PASS: selected Core, дочерний workflow завершён успешно |
| `compatible release manifest` `35504423854` | router final dispatch | `7640bba0` | PASS: manifest published |

UI и shell не запускались повторно для `7640bba0`, потому что после
`c30b437c` этот commit изменял только Core и документацию; router подтвердил
их опубликованные версии и выбрал только Core. Исторические FAIL на старых
SHA не используются как PASS evidence.

## Free-access evidence recovery projection (2026-09-20)

Core теперь имеет симметричный read-back для `FreeAccessEvidence`: JSON,
provider/model/credential-binding/region scope, content hash, timestamps,
invalidation и monotonic revision сверяются с durable row до публикации в
process-local cache. Startup hydration читает только configured provider/model
scopes и игнорирует несовместимые строки fail-closed.

Существующий authenticated `model.catalog` event получил bounded `free_access`
projection с observed/advertised state, activation, allowance, freshness,
confidence, sample count, typed limits и `strict_eligible`; credential binding,
URL, prompt, raw response и secrets не пересекают boundary. Проверки: 19
focused Core tests, 3 local-storage evidence-store tests, `cargo fmt --all` и
`git diff --check`. Core patch повышен `0.0.000289 -> 0.0.000290`; CI для нового
коммита будет проверен после push.

## Memory extraction reentrancy lease (2026-09-20)

Dialog и ambient extraction теперь используют общий cancellation-safe RAII
`ExtractionLease`. Lease удерживается на всём async-вызове извлекателя и
освобождается через `Drop`; конкурентный второй вызов не может обойти общие
ограничения и получает bounded `reentrant` reason в
`memory.extraction.skipped` либо `memory.ambient.skipped`; оба события имеют
структурированные `error_code`, `source` и `operation`, поэтому TracePanel
показывает их тем же безопасным блоком диагностики, что и `task.failed`. В
trace не попадают текст кандидата, prompt, URL или секреты.

Проверка: `cargo test --locked -p evohime-core memory_extraction --no-fail-fast`
— 45 тестов модуля прошли; также выполнены `cargo fmt --all` и
`git diff --check`; Electron `TracePanel` targeted suite — 14 тестов прошли.
Core patch повышен `0.0.000291 -> 0.0.000292`; CI для нового коммита будет
проверен после push.

## Memory extraction durable publication (2026-09-20)

Memory storage получил schema v175 и metadata-only
`memory_extraction_lifecycle`. Dialog/ambient extraction строят opaque
SHA-256 source-basis и idempotency keys; одна транзакция атомарно связывает
`finalizing` lifecycle с вставкой `memory_entries` и `committed` outcome.
Повторный ключ возвращает исходный `memory_id`, а повтор source basis не
создаёт semantic copy. Lifecycle не содержит statement, transcript, prompt,
URL или secrets; publish failures в trace имеют только bounded
`error_code/source/operation/reason`.

Проверка: `cargo test --locked -p evohime-local-storage memory_extraction
--no-fail-fast` — 3/3 теста прошли (migration, atomic idempotency и source-basis
deduplication); выполнены `cargo fmt --all` и `git diff --check`. Core
`memory_extraction` test run был остановлен по запросу пользователя после
перекомпиляции; полный Core acceptance оставлен CI/Windows.
Core patch повышен `0.0.000292 -> 0.0.000293`.

## Local-storage error boundary (2026-09-21)

Общий публичный `StorageError` вынесен из корневого `lib.rs` в отдельный
`storage_error.rs`. Публичный путь `evohime_local_storage::StorageError` и
варианты ошибок не изменились; это только compile-time boundary для дальнейшего
разделения большого storage facade. Core patch повышен `0.0.000298 ->
0.0.000299` по module-router mapping для `evohime-local-storage`.

Локальная проверка и CI evidence для нового коммита будут добавлены после
проверки соответствующего Core workflow.

Следующим storage-шагом публичные event/project/work-item/provenance snapshot
records вынесены в отдельный `records.rs`; их root re-export paths сохранены.
Core marker повышен `0.0.000299 -> 0.0.000300`. Локально прошли полный
`evohime-local-storage` lib suite (406/406), strict clippy и Core+storage
`cargo check`; CI evidence для этого нового коммита будет добавлено после
следующего module-router push.

Runtime/recovery records, diagnostic projections and transition inputs теперь
живут в отдельном `runtime_records.rs`; `RecoveryState` helpers стали
`pub(crate)` только для сохранения внутренней связи с facade. Core marker
повышен `0.0.000300 -> 0.0.000301`; schema, recovery transitions и public
re-export paths не изменялись.

Ledger event INSERT, cached INSERT и duplicate-terminal guard вынесены в
`ledger_helpers.rs`; транзакционные callers используют те же проверки через
`pub(crate)` helpers. Core marker повышен `0.0.000301 -> 0.0.000302`; локально
проверены focused execution-ledger tests, format/diff-check и Core+storage
compile, CI evidence будет добавлено после push десятой commit-группы.

Read-only diagnostics summary и recovery health projection вынесены в
`diagnostics.rs`; bounded table/event limits и SELECT-only semantics сохранены.
Core marker повышен `0.0.000302 -> 0.0.000303`; проверяются diagnostics-focused
tests, strict clippy и Core+storage compile.

JSONL event export вынесен в `event_export.rs`; формат полей, fallback для
невалидного payload и bounded Core-owned event read path сохранены. Core marker
повышен `0.0.000303 -> 0.0.000304`; проверены export-focused test, strict
clippy и Core+storage compile.

Project CRUD, workspace-path lookup и optimistic project-policy update вынесены
в `project_store.rs`; version-conflict behavior и public `LocalDatabase` methods
сохранены. Core marker повышен `0.0.000304 -> 0.0.000305`; проверены project
storage tests, strict clippy и Core+storage compile.

Snapshot save/get/latest-for-task methods вынесены в `snapshot_store.rs`; run
ownership lookup, ordering и payload round-trip не изменились. Core marker
повышен `0.0.000305 -> 0.0.000306`; проверены snapshot-focused tests, strict
clippy и Core+storage compile.

Atomic PRD provenance insertion и read-back вынесены в `provenance_store.rs`;
provenance/work-item transaction boundary и import behavior сохранены. Core
marker повышен `0.0.000306 -> 0.0.000307`; проверены PRD import/provenance
tests, strict clippy и Core+storage compile.

Work-item CRUD, bounded project listing, ready-node selection, optimistic status
update и dependency-cycle guard вынесены в `work_item_store.rs`; graph ordering
и cycle rejection сохранены. Core marker повышен `0.0.000307 -> 0.0.000308`;
перед push проверяются graph/optimistic-storage tests, strict clippy и
Core+storage compile.

Journal append/read paths, tool metrics and bounded event replay вынесены в
`event_store.rs`; `LocalDatabase` facade, transaction helper и replay ordering
сохранены. Core marker повышен `0.0.000308 -> 0.0.000309`; локально прошли
event replay и JSONL export tests, strict clippy, format/diff-check и storage
compile. CI evidence для этого коммита будет добавлено после push десятой
commit-группы.

Run creation, idempotent insertion and typed snapshot read-back вынесены в
`run_store.rs`; `LocalDatabase` API и serialized snapshot fields сохранены.
Core marker повышен `0.0.000309 -> 0.0.000310`; локально проверены run/snapshot
focused tests, strict clippy, format/diff-check и storage compile. CI evidence
для этого коммита будет добавлено после push десятой commit-группы.

Checkpoint creation and latest-read persistence вынесены в
`run_checkpoint_store.rs`; checkpoint ordering and payload fields are unchanged.
Core marker повышен `0.0.000310 -> 0.0.000311`; локально проверены checkpoint
recovery tests, strict clippy, format/diff-check и storage compile. CI evidence
для этого коммита будет добавлено после push десятой commit-группы.

Run and agent effect preparation, state transitions and result read-back
вынесены в `run_effect_store.rs`; transactional insertion and idempotent state
guards сохранены. Core marker повышен `0.0.000311 -> 0.0.000312`; локально
проверены effect/recovery tests, strict clippy, format/diff-check и storage
compile. CI evidence для этого коммита будет добавлено после push десятой
commit-группы.

Run and agent lease acquire/heartbeat/release paths вынесены в
`run_lease_store.rs`; owner, generation, expiry and fencing checks preserved.
Core marker повышен `0.0.000312 -> 0.0.000313`; локально проверены lease/effect
tests, strict clippy, format/diff-check и storage compile. CI evidence для
этого коммита будет добавлено после push десятой commit-группы.

Run and agent effect reconciliation read/write paths вынесены в
`run_reconciliation_store.rs`; idempotent conflict handling and result-state
updates сохранены. Core marker повышен `0.0.000313 -> 0.0.000314`; локально
проверены reconciliation/lease tests, strict clippy, format/diff-check и
storage compile. CI evidence для этого коммита будет добавлено после push
десятой commit-группы.

Run and agent recovery transitions plus latest-state readback вынесены в
`run_recovery_store.rs`; bounded text/evidence validation, idempotency and FSM
transitions сохранены. Core marker повышен `0.0.000314 -> 0.0.000315`; локально
проверены recovery transition tests, strict clippy, format/diff-check и storage
compile. CI evidence для этого коммита будет добавлено после push десятой
commit-группы.

Unknown-effect recovery sweep and run-status update вынесены в
`run_recovery_sweep_store.rs`; lease cleanup, blocked-state marking and durable
recovery event publication сохранены. Core marker повышен `0.0.000315 ->
0.0.000316`; локально проверены recovery sweep tests, strict clippy,
format/diff-check и storage compile. CI evidence для этого коммита будет
добавлено после push десятой commit-группы.

Typed ledger single/batch append and atomic workflow-node transition вынесены
в `ledger_store.rs`; event validation, duplicate-terminal guard and one-commit
node linkage сохранены. Core marker повышен `0.0.000316 -> 0.0.000317`; локально
проверены execution-ledger and workflow-transition tests, strict clippy,
format/diff-check и storage compile. CI evidence для этого коммита будет
добавлено после push десятой commit-группы.

Core-start event publication and startup ledger reconciliation вынесены в
`ledger_reconciliation_store.rs`; dispatch-marker classification, unknown
outcome publication and terminal-outcome guards сохранены. Core marker повышен
`0.0.000317 -> 0.0.000318`; локально проверены core-start/reconciliation tests,
strict clippy, format/diff-check и storage compile. После этого десятого
коммита выполняется обязательный push и обновляется live CI evidence.

Connection accessors, schema-version lookup, events-table inspection and command
deduplication вынесены в `database_access.rs`; публичный `LocalDatabase` API и
deduplication conflict semantics сохранены. Core marker повышен
`0.0.000318 -> 0.0.000319`; локально проверены schema/index, prepared-open и
deduplication tests, format/diff-check и storage compile. CI evidence для новой
commit-группы будет добавлено после её десятого коммита.

Историческая legacy migration transaction и строгий порядок installers вынесены
в `legacy_migration.rs`; backup/rollback, fail-injection и schema version
поведение сохранены. Core marker повышен `0.0.000319 -> 0.0.000320`; локально
прошли migration rollback/idempotency tests, strict clippy, format/diff-check и
Core+storage check. CI evidence для новой commit-группы будет добавлено после
её десятого коммита.

Database open/prepared-open, backup-on-migration-failure и idempotent schema
installation вынесены в `database_lifecycle.rs`; startup order, WAL setup,
schema guards and restore behavior сохранены. Core marker повышен
`0.0.000320 -> 0.0.000321`; локально прошли schema/open/rollback tests, strict
clippy, format/diff-check и Core+storage check. CI evidence для новой
commit-группы будет добавлено после её десятого коммита.

Ambient episode deletion, candidate rejection, proposal expiry, counter
recalculation and retention helpers вынесены в `ambient_store_cleanup.rs`; the
transaction ordering and tombstone/journal semantics are unchanged. Core marker
повышен `0.0.000321 -> 0.0.000322`; все 18 ambient storage tests, strict clippy,
format/diff-check и Core+storage check прошли локально. CI evidence для новой
commit-группы будет добавлено после её десятого коммита.

Ambient SQLite row decoders вынесены в `ambient_store_mapping.rs`; enum parsing,
redaction flags, field ordering and bounded read behavior are unchanged. Core
marker повышен `0.0.000322 -> 0.0.000323`; все 18 ambient tests, strict clippy,
format/diff-check и Core+storage check прошли локально. CI evidence для новой
commit-группы будет добавлено после её десятого коммита.

Ambient records, proposal/counter result types and validation rules вынесены в
`ambient_contract.rs`; public `ambient_store` paths remain compatible through
re-exports, while validation and enum invariants are unchanged. Core marker
повышен `0.0.000323 -> 0.0.000324`; все 18 ambient tests, strict clippy,
format/diff-check и Core+storage check прошли локально. CI evidence для новой
commit-группы будет добавлено после её десятого коммита.

Idempotent typed-memory schema installation вынесена в `memory_schema.rs`, а
`memory_store::install_schema` сохранён через совместимый re-export. Core marker
повышен `0.0.000324 -> 0.0.000325`; все 21 memory storage test, strict clippy,
format/diff-check и Core+storage check прошли локально. CI evidence для новой
commit-группы будет добавлено после её десятого коммита.

Typed-memory SQLite row decoding and conversion errors вынесены в
`memory_mapping.rs`; legacy-column defaults, enum parsing and redacted field
read-back remain unchanged. Core marker повышен `0.0.000325 -> 0.0.000326`;
все 21 memory tests, strict clippy, format/diff-check и Core+storage check
прошли локально. CI evidence для новой commit-группы будет добавлено после её
десятого коммита.

Memory command input records вынесены в `memory_inputs.rs`, а
`memory_store` сохранил прежние crate-visible пути через re-export. Формы
входных данных и ownership семантика не изменены. Core marker повышен
`0.0.000326 -> 0.0.000327`; проверка memory tests, strict clippy,
format/diff-check и Core+storage check выполняется перед коммитом. CI evidence
для новой commit-группы будет добавлено после её десятого коммита.

Inline permissions tests вынесены из `crates/permissions/src/lib.rs` в
`tests.rs`; production-файл уменьшен до 1095 строк, PermissionEngine и
fingerprint/canonical-hash contracts сохранены. Core marker повышен
`0.0.000331 -> 0.0.000332`; 50 permissions tests, strict clippy,
format/diff-check и Core+permissions check прошли локально. CI evidence для
новой commit-группы будет добавлено после её десятого коммита.

Тесты `evohime-local-storage::memory_store` вынесены в
`memory_store_tests.rs`; production-файл `memory_store.rs` уменьшен до 1047
строк, SQL bounds, scope filters, tombstone и session-note contracts
сохранены. Core marker повышен `0.0.000333 -> 0.0.000334`; 21 memory-store
tests, strict clippy, format/diff-check и Core+storage check прошли локально.
CI evidence для новой commit-группы будет добавлено после её десятого
коммита.

Ambient storage tests вынесены из `ambient_store.rs` в
`ambient_store_tests.rs`; production-файл уменьшен до 731 строки, episode,
utterance, tombstone и proposal lifecycle contracts сохранены. Core marker
повышен `0.0.000334 -> 0.0.000335`; 18 ambient-store tests, strict clippy,
format/diff-check и Core+storage check прошли локально. CI evidence для новой
commit-группы будет добавлено после её десятого коммита.

Goal storage tests вынесены из `goal.rs` в `goal_tests.rs`; production-файл
уменьшен до 1330 строк, durable goal/revision/evidence contracts сохранены.
Core marker повышен `0.0.000335 -> 0.0.000336`; 7 goal tests, strict clippy,
format/diff-check и Core+storage check прошли локально. CI evidence для новой
commit-группы будет добавлено после её десятого коммита.

Workflow storage tests вынесены из `workflow_store.rs` в
`workflow_store_tests.rs`; production-файл уменьшен до 984 строк, dispatch
marker, monotonic replay, lease, cancellation и crash-recovery contracts
сохранены. Core marker повышен `0.0.000336 -> 0.0.000337`; 8 workflow-store
tests, format/diff-check прошли локально. CI evidence для новой commit-группы
будет добавлено после её десятого коммита.

Context ledger storage tests вынесены из `context_ledger_store.rs` в
`context_ledger_store_tests.rs`; production-файл уменьшен до 626 строк,
immutable hash, usage, bounded projection, retention, receipt pinning и
concurrent append contracts сохранены. Core marker повышен
`0.0.000337 -> 0.0.000338`; 10 context-ledger tests, format/diff-check
прошли локально. CI evidence для новой commit-группы будет добавлено после
её десятого коммита.

Model provenance storage tests вынесены из `model_provenance.rs` в
`model_provenance_tests.rs`; production-файл уменьшен до 1264 строк,
idempotent commit, nested source refs, request scoping, schema migration и
failed-lineage rollback contracts сохранены. Core marker повышен
`0.0.000338 -> 0.0.000339`; 5 model-provenance tests, format/diff-check
прошли локально. CI evidence для новой commit-группы будет добавлено после
её десятого коммита.

Task checkpoint storage tests вынесены из `task_checkpoint.rs` в
`task_checkpoint_tests.rs`; production-файл уменьшен до 1237 строк,
deterministic sealing, provenance authority, workspace/secret bounds,
immutable idempotent persistence и schema-backup contracts сохранены. Core
marker повышен `0.0.000339 -> 0.0.000340`; 10 task-checkpoint tests,
format/diff-check прошли локально. CI evidence для новой commit-группы будет
добавлено после её десятого коммита.

Execution ledger tests вынесены из `execution_ledger.rs` в
`execution_ledger_tests.rs`; production-файл уменьшен до 818 строк, event
body round-trip, bounded/redacted fields, state transition, dispatch marker,
scope validation и idempotent schema migration contracts сохранены. Core
marker повышен `0.0.000340 -> 0.0.000341`; 20 execution-ledger tests,
format/diff-check прошли локально. CI evidence для новой commit-группы будет
добавлено после её десятого коммита.

Conversation event-log tests вынесены из `conversation_event_log_store.rs` в
`conversation_event_log_store_tests.rs`; production-файл уменьшен до 754
строк, conversation binding, idempotent message acceptance, stable cursor,
dispatch retry и schema migration contracts сохранены. Core marker повышен
`0.0.000341 -> 0.0.000342`; 7 conversation-event-log tests,
format/diff-check прошли локально. CI evidence для новой commit-группы будет
добавлено после её десятого коммита.

Artifact storage tests вынесены из `artifact_store.rs` в
`artifact_store_tests.rs`; production-файл уменьшен до 621 строки, binary
round-trip, owner/child access, privacy labels, deduplication, corruption,
TTL/quota eviction и tombstone contracts сохранены. Core marker повышен
`0.0.000342 -> 0.0.000343`; 11 artifact-store tests, format/diff-check
прошли локально. CI evidence для новой commit-группы будет добавлено после
её десятого коммита.

Automation storage tests вынесены из `automation_store.rs` в
`automation_store_tests.rs`; production-файл уменьшен до 667 строк,
owner-scoped idempotency, immutable preset snapshot, schedule CAS fencing,
archive/restore checksum и retention contracts сохранены. Core marker
повышен `0.0.000343 -> 0.0.000344`; 4 automation-store tests,
format/diff-check прошли локально. CI evidence для новой commit-группы будет
добавлено после её десятого коммита.

Child storage tests вынесены из `child_store.rs` в `child_store_tests.rs`;
production-файл уменьшен до 608 строк, bounded handoff/request/report
contracts, sequence atomicity и checkpoint round-trip сохранены. Core marker
повышен `0.0.000344 -> 0.0.000345`; 5 child-store tests,
format/diff-check прошли локально. CI evidence для новой commit-группы будет
добавлено после её десятого коммита.

Feedback storage tests вынесены из `feedback_store.rs` в
`feedback_store_tests.rs`; production-файл уменьшен до 365 строк,
field bounds, redaction, telemetry gate, signal aggregation и SQLite
round-trip contracts сохранены. Core marker повышен `0.0.000345 -> 0.0.000346`;
5 feedback-store tests, format/diff-check прошли локально. CI evidence для
новой commit-группы будет добавлено после её десятого коммита.

Research storage tests вынесены из `research_store.rs` в
`research_store_tests.rs`; production-файл уменьшен до 207 строк, bounded
evidence fields, deterministic provenance listing, round-trip и deletion
contracts сохранены. Core marker повышен `0.0.000346 -> 0.0.000347`; 3
research-store tests, format/diff-check прошли локально. CI evidence для
новой commit-группы будет добавлено после её десятого коммита.

Retained child storage tests вынесены из `retained_child_store.rs` в
`retained_child_store_tests.rs`; production-файл уменьшен до 318 строк,
scope/deduplication, mailbox limit и unknown-delivery terminal-state
contracts сохранены. Core marker повышен `0.0.000347 -> 0.0.000348`; 3
retained-child-store tests, format/diff-check прошли локально. CI evidence
для новой commit-группы будет добавлено после её десятого коммита.

Backup storage tests вынесены из `backup.rs` в `backup_tests.rs`;
production-файл уменьшен до 921 строки, safe manifest preview, checksum
validation, cancellation, retention rotation, safety backup и atomic restore
contracts сохранены. Core marker повышен `0.0.000348 -> 0.0.000349`; 5
backup tests, format/diff-check прошли локально. CI evidence для новой
commit-группы будет добавлено после её десятого коммита.

Analysis kernel storage tests вынесены из `analysis_kernel.rs` в
`analysis_kernel_tests.rs`; production-файл уменьшен до 611 строк, canonical
hash, secret/ephemeral object rejection, stale revision fencing, bounded
listing и crash recovery contracts сохранены. Core marker повышен
`0.0.000349 -> 0.0.000350`; 6 analysis-kernel tests, format/diff-check
прошли локально. CI evidence для новой commit-группы будет добавлено после
её десятого коммита.

Continuation storage tests вынесены из `continuation_store.rs` в
`continuation_store_tests.rs`; production-файл уменьшен до 614 строк,
idempotent schema/reservation, immutable gate result и stop compare-and-set
contracts сохранены. Core marker повышен `0.0.000350 -> 0.0.000351`; 3
continuation-store tests, format/diff-check прошли локально. CI evidence для
новой commit-группы будет добавлено после её десятого коммита.

Scratchpad storage tests вынесены из `scratchpad_store.rs` в
`scratchpad_store_tests.rs`; production-файл уменьшен до 354 строк,
confirmation basis, immutable revisions, recovery-on-shutdown, bounded
projection, task clearing и privacy/offload contracts сохранены. Core marker
повышен `0.0.000351 -> 0.0.000352`; 11 scratchpad-store tests,
format/diff-check прошли локально. CI evidence для новой commit-группы будет
добавлено после её десятого коммита.

Durable background execution storage tests вынесены из
`durable_background_execution_store.rs` в
`durable_background_execution_store_tests.rs`; production-файл уменьшен до
430 строк, bounded metadata, idempotent waits и automation-run linkage
contracts сохранены. Core marker повышен `0.0.000352 -> 0.0.000353`; 1
durable-background test, format/diff-check прошли локально. CI evidence для
новой commit-группы будет добавлено после её десятого коммита.

Linux CLI boundary закреплён интеграционным тестом
`crates/evohime-cli/tests/linux_platform_boundary.rs`: `doctor`, `run` и
`status` без Windows Core возвращают exit code 7 и `core_unavailable`; весь
`cargo test -p evohime-cli` (11 library tests и 1 Linux boundary test) прошёл
локально. Публикуемый CLI marker не менялся: изменение test-only.

Plan artifact storage tests вынесены из `plan_artifact.rs` в
`plan_artifact_tests.rs`; production-файл уменьшен до 425 строк, deterministic
sealing, revision transition and stale-write contracts сохранены. Core marker
повышен `0.0.000353 -> 0.0.000354`; 1 plan-artifact test,
format/diff-check прошли локально. CI evidence для новой commit-группы будет
добавлено после её десятого коммита.

Provider profile catalog tests вынесены из
`provider_profile_catalog_store.rs` в
`provider_profile_catalog_store_tests.rs`; production-файл уменьшен до 370
строк, scoped revision idempotency, endpoint validation, secret-like scope и
catalog bounds contracts сохранены. Core marker повышен
`0.0.000354 -> 0.0.000355`; 3 provider-profile-catalog tests,
format/diff-check прошли локально. CI evidence для новой commit-группы будет
добавлено после её десятого коммита.

Execution-environment profile tests вынесены из
`execution_environment_profiles_store.rs` в
`execution_environment_profiles_store_tests.rs`; production-файл уменьшен до
232 строк, monotonic revisions, atomic activation, stale snapshot fencing,
run binding и idempotency replay contracts сохранены. Core marker повышен
`0.0.000355 -> 0.0.000356`; 6 execution-environment tests,
format/diff-check прошли локально. CI evidence для новой commit-группы будет
добавлено после её десятого коммита.

Persistent agent registry tests вынесены из
`persistent_agent_registry_store.rs` в
`persistent_agent_registry_store_tests.rs`; production-файл уменьшен до 402
строк, revision idempotency, stale assignment fencing, immutable reporting
history, goal binding и command-outcome replay contracts сохранены. Core
marker повышен `0.0.000356 -> 0.0.000357`; 6 persistent-agent tests,
format/diff-check прошли локально. CI evidence для новой commit-группы будет
добавлено после её десятого коммита.

Refinement storage tests вынесены из `refinement_store.rs` в
`refinement_store_tests.rs`; production-файл уменьшен до 407 строк,
optimistic transition/idempotency, revision round-trip и pre-write payload
bounds contracts сохранены. Core marker повышен `0.0.000357 -> 0.0.000358`; 2
refinement-store tests, format/diff-check прошли локально. CI evidence для
новой commit-группы будет добавлено после её десятого коммита.

Grounded research storage tests вынесены из `grounded_research_store.rs` в
`grounded_research_store_tests.rs`; production-файл уменьшен до 555 строк,
revision idempotency и immutable artifact coverage contracts сохранены. Core
marker повышен `0.0.000358 -> 0.0.000359`; 1 grounded-research test,
format/diff-check прошли локально. CI evidence для новой commit-группы будет
добавлено после её десятого коммита.

Visual workflow builder storage tests вынесены из
`visual_workflow_builder_store.rs` в
`visual_workflow_builder_store_tests.rs`; production-файл уменьшен до 165
строк, idempotent schema, draft revisions, layout/execution hash separation,
stale handoff fencing и atomic publish contracts сохранены. Core marker
повышен `0.0.000359 -> 0.0.000360`; 4 visual-workflow tests,
format/diff-check прошли локально. CI evidence для новой commit-группы будет
добавлено после её десятого коммита.

Agent Git change-set storage tests вынесены из
`agent_git_change_sets_store.rs` в
`agent_git_change_sets_store_tests.rs`; production-файл уменьшен до 289
строк, idempotency claim ownership, paired rollback, bounded candidate write
и schema migration contracts сохранены. Core marker повышен
`0.0.000360 -> 0.0.000361`; 4 agent-git-change-set tests,
format/diff-check прошли локально. CI evidence для новой commit-группы будет
добавлено после её десятого коммита.

Capability storage tests вынесены из `capability_store.rs` в
`capability_store_tests.rs`; production-файл уменьшен до 241 строки,
manifest round-trip/upsert, newest-first listing, staged-update rollback и
field bounds contracts сохранены. Core marker повышен
`0.0.000361 -> 0.0.000362`; 5 capability-store tests,
format/diff-check прошли локально. CI evidence для новой commit-группы будет
добавлено после её десятого коммита.

Общий storage unit-suite разделён на `tests_schema.rs` и `tests_runtime.rs`,
а `tests.rs` оставлен тонким агрегатором общих fixtures. Все 406 тестов
`evohime-local-storage`, strict clippy, format/diff-check и Core+storage check
прошли локально. Runtime-код и Core marker не менялись: изменение test-only.

Artifact handoff registry tests вынесены из
`artifact_handoff_registry_store.rs` в
`artifact_handoff_registry_store_tests.rs`; production-файл уменьшен до 216
строк, additive schema, command idempotency, atomic acceptance, replay
metadata и bounded listing contracts сохранены. 5 artifact-handoff tests,
format/diff-check прошли локально; изменение test-only, Core marker не менялся.

Context command storage tests вынесены из `context_command_store.rs` в
`context_command_store_tests.rs`; production-файл уменьшен до 222 строк,
mutation audit, exactly-once summarize consumption, pin isolation и sliding
rate-limit contracts сохранены. 6 context-command tests, format/diff-check
прошли локально; изменение test-only, Core marker не менялся.

Toolkit storage tests вынесены из `toolkit_store.rs` в
`toolkit_store_tests.rs`; production-файл уменьшен до 233 строк, lifecycle
reopen, rollback audit, rediscovery idempotency и quarantine fail-closed
contracts сохранены. 3 toolkit-store tests, format/diff-check прошли
локально; изменение test-only, Core marker не менялся.

Capability selection tests вынесены из `capability_selection_store.rs` в
`capability_selection_store_tests.rs`; production-файл уменьшен до 189 строк,
pinned selection reconnect, per-task overwrite, deletion и field-bound
contracts сохранены. 3 capability-selection tests, format/diff-check прошли
локально; изменение test-only, Core marker не менялся.

Free-access evidence tests вынесены из `free_access_evidence_store.rs` в
`free_access_evidence_store_tests.rs`; production-файл уменьшен до 247 строк,
scoped revision fencing, idempotency, raw provider-material rejection и
secret-like scope rejection contracts сохранены. 3 free-access tests,
format/diff-check прошли локально; изменение test-only, Core marker не менялся.

Conversation bridge adapter tests вынесены из
`conversation_bridge_adapters_store.rs` в
`conversation_bridge_adapters_store_tests.rs`; production-файл уменьшен до
200 строк, bridge/binding identity checks, idempotency, cascading cleanup,
revision fencing и payload bounds contracts сохранены. 7 conversation-bridge
tests, strict clippy, Core+storage check, format/diff-check прошли локально;
изменение test-only, Core marker не менялся.

Workflow package import tests вынесены из `workflow_package_store.rs` в
`workflow_package_store_tests.rs`; production-файл уменьшен до 252 строк,
metadata-only import, pending listing и committed transition contracts
сохранены. 1 workflow-package test, strict clippy, Core+storage check,
format/diff-check прошли локально; изменение test-only, Core marker не
менялся.

Reconciliation verifier tests вынесены из `reconciliation_verifier.rs` в
`reconciliation_verifier_tests.rs`; production-файл уменьшен до 177 строк,
file/database/process evidence decisions, size bound и deterministic
serialization contracts сохранены. 6 reconciliation-verifier tests, strict
clippy, Core+storage check, format/diff-check прошли локально; изменение
test-only, Core marker не менялся.

Model-limit storage tests вынесены из `model_limit_store.rs` в
`model_limit_store_tests.rs`; production-файл уменьшен до 149 строк,
window round-trip, unknown-window semantics, overwrite, listing bound и empty
identifier validation contracts сохранены. 5 model-limit tests, strict
clippy, Core+storage check, format/diff-check прошли локально; изменение
test-only, Core marker не менялся.

Team SOP protocol/session tests вынесены из `team_sop_protocols_store.rs` в
`team_sop_protocols_store_tests.rs`; production-файл уменьшен до 76 строк,
immutable protocol history, listing and payload bounds, session version fence
и duplicate-version protection contracts сохранены. 7 Team SOP tests, strict
clippy, Core+storage check, format/diff-check прошли локально; изменение
test-only, Core marker не менялся.

Memory extraction lifecycle tests вынесены из `memory_extraction_store.rs` в
`memory_extraction_store_tests.rs`; production-файл уменьшен до 147 строк,
atomic publication, idempotent replay и source-basis deduplication contracts
сохранены. 2 memory-extraction tests, strict clippy, Core+storage check,
format/diff-check прошли локально; изменение test-only, Core marker не
менялся.

Integration provider metadata tests вынесены из `integration_provider_store.rs`
в `integration_provider_store_tests.rs`; production-файл уменьшен до 75 строк,
secret-free metadata, immutable manifest versions, wildcard-safe dependency
report и manifest bounds contracts сохранены. 4 integration-provider tests,
strict clippy, Core+storage check, format/diff-check прошли локально;
изменение test-only, Core marker не менялся.

Team coordinator storage test вынесен из `team_coordinator_store.rs` в
`team_coordinator_store_tests.rs`; production-файл уменьшен до 151 строки,
revision-fenced work-item replacement, additive schema и idempotency lookup
contracts сохранены. 1 team-coordinator test, strict clippy, Core+storage
check, format/diff-check прошли локально; изменение test-only, Core marker не
менялся.

Workspace checkpoint test вынесен из `workspace_state_checkpoint.rs` в
`workspace_state_checkpoint_tests.rs`; production-файл уменьшен до 162 строк,
checkpoint metadata round-trip и restore-journal append contracts сохранены.
1 workspace-checkpoint test, strict clippy, Core+storage check,
format/diff-check прошли локально; изменение test-only, Core marker не
менялся.

External coding-agent adapter tests вынесены из
`external_coding_agent_adapter_store.rs` в
`external_coding_agent_adapter_store_tests.rs`; production-файл уменьшен до
96 строк, event idempotency и stale/duplicate preset revision fences
сохранены. 3 external-agent tests, strict clippy, Core+storage check,
format/diff-check прошли локально; изменение test-only, Core marker не
менялся.

Event-trigger runtime tests вынесены из `event_trigger_runtime_store.rs` в
`event_trigger_runtime_store_tests.rs`; production-файл уменьшен до 87 строк,
secret-free schema, deduplication, immutable event payloads, definition bounds
и duplicate-version idempotency contracts сохранены. 3 event-trigger tests,
strict clippy, Core+storage check, format/diff-check прошли локально;
изменение test-only, Core marker не менялся.

Execution backend registry tests вынесены из
`execution_backend_registry_store.rs` в
`execution_backend_registry_store_tests.rs`; production-файл уменьшен до 90
строк, idempotent metadata, stale-version fencing, listing bound и capability
payload limit contracts сохранены. 4 execution-backend tests, strict clippy,
Core+storage check, format/diff-check прошли локально; изменение test-only,
Core marker не менялся.

Archive and listener-runtime update helpers вынесены из
`evohime-update-agent/src/main.rs` в `update_agent_artifacts.rs`; production
`main.rs` уменьшен до 1796 строк, CLI and update transaction contracts
сохранены. Updater marker повышен `0.0.000122 -> 0.0.000123`; 18 library tests
и 35 binary tests, strict clippy, format/diff-check и updater check прошли
локально. CI evidence для новой commit-группы будет добавлено после её
десятого коммита.

Transaction tests вынесены из `crates/evohime-updater/src/lib.rs` в
`transaction_tests.rs`; production-файл уменьшен до 1269 строк, rollback,
recovery и staged-apply contracts сохранены. Transaction marker повышен
`0.0.000066 -> 0.0.000067`; 35 library tests и 3 transaction-binary tests,
strict clippy, format/diff-check и updater check прошли локально. CI evidence
для новой commit-группы будет добавлено после её десятого коммита.

Inline registry tests `evohime-tool-runtime` вынесены в `registry_tests.rs`;
production-файл `registry.rs` уменьшен до 1297 строк, tool preflight,
approval и manifest contracts сохранены. Core marker повышен
`0.0.000332 -> 0.0.000333`; 157 unit tests, 6 network integration tests,
7 stage3 integration tests, strict clippy, format/diff-check и Core+tool-runtime
check прошли локально; один cargo test остаётся штатно ignored.

Memory read-query builders и общий SELECT column contract вынесены в
`memory_queries.rs`; порядок колонок, predicates, bind-позиции и сортировка не
изменены. Core marker повышен `0.0.000327 -> 0.0.000328`; проверка memory
tests, strict clippy, format/diff-check и Core+storage check выполняется перед
коммитом. CI evidence для новой commit-группы будет добавлено после её
десятого коммита.

Receipt runtime platform clocks and boot-marker handling вынесены в
`runtime_platform.rs`; Linux `/proc/uptime`, Windows `GetTickCount64`,
owner-only marker fallback и fail-closed errors сохранены. Verifier marker
повышен `0.0.000041 -> 0.0.000042`; runtime tests, strict clippy,
format/diff-check и Core+receipts check прошли локально. Полный receipts test
на Linux имеет существующие DPAPI-only chain/export failures
`UnsupportedPlatform`; CI evidence для новой commit-группы будет добавлено
после её десятого коммита.

Receipt runtime public models, error type and signer boundary вынесены в
`runtime_contract.rs`; прежние `evohime_receipts::runtime::*` paths сохранены
через re-export. Runtime state representations и serialization contracts не
изменены. Verifier marker повышен `0.0.000042 -> 0.0.000043`; 36 runtime
tests, strict clippy, format/diff-check и Core+receipts check прошли локально.
CI evidence для новой commit-группы будет добавлено после её десятого
коммита.

Receipt capability snapshot, policy-decision and action-binding persistence
вынесены в `runtime_policy.rs`; SQL idempotency, conflict checks и публичные
runtime paths сохранены через re-export. Verifier marker повышен
`0.0.000043 -> 0.0.000044`; 36 runtime tests, strict clippy,
format/diff-check и Core+receipts check прошли локально. CI evidence для
новой commit-группы будет добавлено после её десятого коммита.

Receipt append retry transaction guard вынесен в `runtime_transaction.rs`;
BEGIN IMMEDIATE retry schedule, busy metrics, rollback-on-drop и chain conflict
behavior сохранены. Verifier marker повышен `0.0.000044 -> 0.0.000045`; 36
runtime tests, strict clippy, format/diff-check и Core+receipts check прошли
локально. CI evidence для новой commit-группы будет добавлено после её
десятого коммита.

Receipt payload redaction, bounded previews, canonical action payload assembly
и parent approval reference validation вынесены в `runtime_payload.rs`;
credential redaction, byte bounds, UUID-v7 validation and serialized payload
fields сохранены. Verifier marker повышен `0.0.000045 -> 0.0.000046`; 36
runtime tests, strict clippy, format/diff-check и Core+receipts check прошли
локально. CI evidence для новой commit-группы будет добавлено после её
десятого коммита.

Signed action receipt assembly вынесена в `runtime_signing.rs`; chain-head
consistency check, canonical payload/envelope hashing, signature boundary,
append metrics and read-only sampling metrics сохранены. Verifier marker
повышен `0.0.000046 -> 0.0.000047`; 36 runtime tests, strict clippy,
format/diff-check и Core+receipts check прошли локально. CI evidence для
новой commit-группы будет добавлено после её десятого коммита.

Receipt startup recovery orchestration вынесена в `runtime_recovery.rs`;
quick-check safe mode, approval expiry, terminal reconciliation, quarantine
invariants, recovery metrics and ready/read-only guard transitions сохранены.
Verifier marker повышен `0.0.000047 -> 0.0.000048`; 36 runtime tests, strict
clippy, format/diff-check и Core+receipts check прошли локально. CI evidence
для новой commit-группы будет добавлено после её десятого коммита.

Bounded receipt recovery projections and deterministic read-only sampling
вынесены в `runtime_projection.rs`; AES-GCM envelope bounds, recovery-code
validation, marker canonicalization and sampling hash contract сохранены.
Verifier marker повышен `0.0.000048 -> 0.0.000049`; 36 runtime tests, strict
clippy, format/diff-check и Core+receipts check прошли локально. CI evidence
для новой commit-группы будет добавлено после её десятого коммита.

Receipt SQLite schema installation and legacy compatibility upgrades вынесены
в `runtime_schema.rs`; table definitions, additive columns, request-commit
rebuild and idempotent defaults сохранены. Verifier marker повышен
`0.0.000049 -> 0.0.000050`; 36 runtime tests, strict clippy,
format/diff-check и Core+receipts check прошли локально. CI evidence для
новой commit-группы будет добавлено после её десятого коммита.

Model-request receipt input contract вынесен в `runtime_request_contract.rs`,
а прежний `runtime::ModelRequestReceiptInput` сохранён через re-export.
Поля, ownership и request-commit serialization contract не изменены.
Verifier marker повышен `0.0.000050 -> 0.0.000051`; 36 runtime tests, strict
clippy, format/diff-check и Core+receipts check прошли локально. CI evidence
для новой commit-группы будет добавлено после её десятого коммита.

Verifier CI failure на Windows исправлен: `runtime_platform.rs` теперь
условно импортирует Linux-only boot-marker dependencies, сохраняя Windows
`GetTickCount64` path без unused imports. Verifier marker повышен
`0.0.000051 -> 0.0.000052`; локальные Linux runtime tests, strict clippy,
format/diff-check и Core+receipts check должны быть повторены перед commit.
Новый CI evidence будет проверен по exact SHA после push.

Live CI evidence for `5c0487c05c65cde0e5a28a0ed0942e8a4cf0b744`: module router
run `35557026511`, verifier run `35557060894` и compatible release manifest
run `35557265043` завершились успешно. Windows verifier test, strict clippy,
release build и publication прошли; опубликован
`module-verifier-v0.0.000052` с `evohime-verify.exe` и
`verifier.manifest.json`.

Inline `runtime::tests` вынесены в `runtime_tests.rs`; production-файл
`runtime.rs` уменьшен до 1659 строк, поведение и публичный test path
сохранены через явный `#[path]` module declaration. Verifier marker повышен
`0.0.000052 -> 0.0.000053`; 36 runtime tests, strict clippy,
format/diff-check и Core+receipts check прошли локально. CI evidence для
новой commit-группы будет добавлено после её десятого коммита.

Тесты `key_lifecycle::tests` вынесены в `key_lifecycle_tests.rs`; production-файл
`key_lifecycle.rs` уменьшен до 1902 строк без изменения публичного модуля.
Verifier marker повышен `0.0.000053 -> 0.0.000054`; 5 key-lifecycle tests,
strict clippy, format/diff-check и Core+receipts check прошли локально. CI
evidence для новой commit-группы будет добавлено после её десятого коммита.

Тесты `evohime-updater` вынесены из `main.rs` в `tests.rs`; production-файл
уменьшен до 2275 строк. Linux-only fixture исправлен на минимальный валидный
x64 PE, поэтому updater package test больше не зависит от формата текущего
ELF-тестового процесса. Updater marker повышен `0.0.000121 -> 0.0.000122`;
18 library tests и 35 binary tests, strict clippy, format/diff-check и check
updater crates прошли локально. CI evidence для новой commit-группы будет
добавлено после её десятого коммита.

IPC workspace command dispatch разделён между `ipc_bridge_workspace_commands.rs`
и `ipc_bridge_workspace_commands_extensions.rs`; публичные `pub(crate)` методы
и dispatch-контракт сохранены. Core marker повышен `0.0.000328 -> 0.0.000329`;
strict clippy и format/diff-check прошли локально. Linux Core lib suite:
943/948 тестов прошли, 5 DPAPI-зависимых receipt IPC сценариев завершились
ожидаемым `UnsupportedPlatform`; CI evidence для новой commit-группы будет
добавлено после её десятого коммита.

Тесты `free_provider_reliability_routing` вынесены в
`free_provider_reliability_routing_tests.rs`; production-файл уменьшен до
1536 строк, provider profile/catalog/reliability contracts сохранены.
Core marker повышен `0.0.000329 -> 0.0.000330`; 19 routing tests,
format/diff-check прошли локально. CI evidence для новой commit-группы будет
добавлено после её десятого коммита.

Большой inline test-модуль `evohime-local-storage/src/lib.rs` вынесен в
`tests.rs`; production-файл уменьшен до 201 строки без изменения storage API.
Core marker повышен `0.0.000330 -> 0.0.000331`; 406 storage tests, strict
clippy, format/diff-check и Core+storage check прошли локально. CI evidence
для новой commit-группы будет добавлено после её десятого коммита.

Inline permissions tests вынесены из `crates/permissions/src/lib.rs` в
`tests.rs`; production-файл уменьшен до 1095 строк, PermissionEngine и
fingerprint/canonical-hash contracts сохранены. Core marker повышен
`0.0.000331 -> 0.0.000332`; 50 permissions tests, strict clippy,
format/diff-check и Core+permissions check прошли локально. CI evidence для
новой commit-группы будет добавлено после её десятого коммита.

Cloud provider profiles добавлены для OpenAI-compatible transports и
Cloudflare Workers AI: discovery сохраняет границы размера/пагинации, профиль
и модель выбираются явно, а routing preflight использует только подтверждённые
capabilities. Core, shell-host и ui-bundle markers повышены соответственно
`0.0.000373 -> 0.0.000374`, `0.0.000105 -> 0.0.000106` и
`0.0.000116 -> 0.0.000117`. Локально прошли Core+model-gateway tests (965 и
81 тест), strict clippy, fmt, Rustdoc gates, Electron protocol/typecheck/tests/
bundle gates и security, license, release-evidence, documentation и module
router gates. Для commit
[`9c49ff6b4ce47cee7be8253da87d703726e931c6`](https://github.com/rkfsociety/EvoHime/commit/9c49ff6b4ce47cee7be8253da87d703726e931c6)
успешно завершились полный [Windows package acceptance](https://github.com/rkfsociety/EvoHime/actions/runs/36086090323),
[Rust documentation](https://github.com/rkfsociety/EvoHime/actions/runs/36086047609),
[module router](https://github.com/rkfsociety/EvoHime/actions/runs/36086047603),
[Core](https://github.com/rkfsociety/EvoHime/actions/runs/36086097413),
[shell-host](https://github.com/rkfsociety/EvoHime/actions/runs/36086095706),
[UI bundle](https://github.com/rkfsociety/EvoHime/actions/runs/36086094098) и
[compatible release manifest](https://github.com/rkfsociety/EvoHime/actions/runs/36088178539)
workflows. Опубликованы `module-core-v0.0.000374`,
`module-shell-host-v0.0.000106` и `module-ui-bundle-v0.0.000117`.

Empirical free-access verification (plan 174) is complete. Local Core (974),
local-storage (409 unit and 13 doc), model-gateway, and Electron suites passed;
strict clippy, formatting, Rust documentation, protocol/typecheck, production
bundle, release, security, license, documentation, and module-router gates
passed. The Electron suite reported 682 passed and 4 skipped. Full Windows
native-package acceptance, including Rust/security gates, real-Core IPC E2E,
Electron package build, and package smoke matrix, passed for commit
[`7fa1af30ff2071da390828c1137a7df59308a864`](https://github.com/rkfsociety/EvoHime/commit/7fa1af30ff2071da390828c1137a7df59308a864).
The exact-commit [Windows acceptance](https://github.com/rkfsociety/EvoHime/actions/runs/36112034614),
[Rust documentation](https://github.com/rkfsociety/EvoHime/actions/runs/36111981735),
[module router](https://github.com/rkfsociety/EvoHime/actions/runs/36111981759),
[Core module](https://github.com/rkfsociety/EvoHime/actions/runs/36112046062),
[shell-host module](https://github.com/rkfsociety/EvoHime/actions/runs/36112043741),
[UI bundle](https://github.com/rkfsociety/EvoHime/actions/runs/36112041270), and
[compatible release manifest](https://github.com/rkfsociety/EvoHime/actions/runs/36114759101)
workflows all succeeded. Published release tags point to that same commit:
`module-core-v0.0.000375`, `module-shell-host-v0.0.000107`, and
`module-ui-bundle-v0.0.000118`.

## Memory Ingestion Integrity (plan 175)

Memory extraction recovery and freshness were extended in additive schema v176.
Core persists eligible source metadata before `TaskCompleted`, enforces typed
origin/root/depth during capture and recovery, and routes restart reconciliation
through the existing bounded coordinator hook. Candidate publication uses a
stable slot plus source-order/head-revision CAS. Every auxiliary extractor
provider dispatch now requires its durable Model Request Provenance v1 envelope,
receipt and dispatch marker. `memory.extraction` projects bounded lifecycle
metadata to the read-only OperationsPanel without memory body or prompt.

Local checks on the implementation checkout: `cargo check --locked -p
evohime-core --all-targets -j 1`; `cargo clippy --locked -p evohime-core
--all-targets -j 1 -- -D warnings`; 3 Core memory runtime tests, 4 recovery
integration tests, 2 Core projection tests, and the full local-storage suite
(421 unit and 13 doc tests) passed. Electron OperationsPanel tests passed 18/18
and renderer TypeScript check passed. Workspace `cargo doc --workspace
--no-deps --locked` completed. Security evaluation, module-router, module-release
and license-inventory gates passed. `cargo fmt --all -- --check` passed.

Published module markers are `core 0.0.000376` and `ui-bundle 0.0.000119`; only
those two source modules changed. Implementation commit
[`927a7dcefa54bec49f09714a8d08658f6b77fec8`](https://github.com/rkfsociety/EvoHime/commit/927a7dcefa54bec49f09714a8d08658f6b77fec8)
passed [Rust documentation](https://github.com/rkfsociety/EvoHime/actions/runs/36156741701)
and the [UI bundle module workflow](https://github.com/rkfsociety/EvoHime/actions/runs/36156813850).
The UI release `module-ui-bundle-v0.0.000119` was published from that commit.

The first Core module run reached the 30-minute job timeout during the release
build after Core tests and lint succeeded; the module router consequently
reported that Core run as cancelled. CI-only commit
[`267acd275b797d7a5c7694e595779bf91c9664c7`](https://github.com/rkfsociety/EvoHime/commit/267acd275b797d7a5c7694e595779bf91c9664c7)
raised the Core job timeout to 45 minutes without changing module versions.
The follow-up [Core module workflow](https://github.com/rkfsociety/EvoHime/actions/runs/36160575907)
passed format, all five Core crate test suites, lint, release build and stable
module publication; the [module router](https://github.com/rkfsociety/EvoHime/actions/runs/36160480489)
also passed. Core release `module-core-v0.0.000376` was published.

The full native package acceptance run was cancelled before completion after
the validation scope was narrowed to affected modules. Its partial output is
not treated as evidence; validation followed the affected module workflows and
directly relevant Rust documentation workflow.

## Core-owned Image Generation and Editing (plan 177)

Pre-commit local evidence on Windows: `cargo fmt --all -- --check`,
`git diff --check`, and `cargo check --locked -p evohime-model-gateway
-p evohime-local-storage -p evohime-core --all-targets -j1` passed. Focused
tests passed: Core image generation 7/7; local-storage image job 3/3 and atomic
artifact batch/quota 1/1; ModelGateway image contract/unavailable 2/2; Electron
shell bridge 71/71. Generated protocol bindings matched the canonical proto,
and Electron main/renderer TypeScript checks passed. The Electron shell build
passed during implementation. No live compatible provider was available, so
provider-side image generation and full native-package acceptance remain
unverified. Exact-commit GitHub CI evidence is pending the authorized push.

The Core release marker advanced from `0.0.000377` to `0.0.000378`; the UI
bundle marker advanced from `0.0.000120` to `0.0.000121`, matching the source
paths selected by the Core and UI bundle module workflows. Module router is
expected to dispatch those two releases after the push; it has not yet run.

## Guided Capability Recipes (plan 176)

Implementation commit
[`39bf340d38f56a3bf8d2abf09ec7cbb4f2987bdf`](https://github.com/rkfsociety/EvoHime/commit/39bf340d38f56a3bf8d2abf09ec7cbb4f2987bdf)
passed the exact-commit [Core module workflow](https://github.com/rkfsociety/EvoHime/actions/runs/36191335248)
(format, all Core tests, lint, release build and stable publication),
[Rust documentation and doc-tests](https://github.com/rkfsociety/EvoHime/actions/runs/36191281975),
and [module router](https://github.com/rkfsociety/EvoHime/actions/runs/36191282074).
Core release `module-core-v0.0.000377` points to the implementation commit.
The affected Electron [shell-host](https://github.com/rkfsociety/EvoHime/actions/runs/36188048592)
and [UI bundle](https://github.com/rkfsociety/EvoHime/actions/runs/36188044890)
module workflows passed on the immediately preceding implementation commit
`58bdd0df675d2cc9656780e74411fae432af4663`; the intervening changes were
Core-only Rust fixes. No full native package acceptance run was required by the
plan's narrowed verification scope.

## Core-owned Prompt Strategy Profiles v1 (plan 179)

Implemented and pushed in `cbe5a595fb68c3162c9790bced2edfe1a5a92a66`: schema v179 strategy registry, resolver/runtime snapshot and recovery, benchmark identity and promotion evidence checks, guided recipe pin/recovery, authenticated Core operations, and bounded Electron metadata projection. Exact-SHA acceptance passed: [Core tests, lint, release build and publication](https://github.com/rkfsociety/EvoHime/actions/runs/36289592599), [Rust documentation and doctests](https://github.com/rkfsociety/EvoHime/actions/runs/36289562486), [module router](https://github.com/rkfsociety/EvoHime/actions/runs/36289562470), and [compatible release manifest](https://github.com/rkfsociety/EvoHime/actions/runs/36291084440). Core `0.0.000381` was published as [module-core-v0.0.000381](https://github.com/rkfsociety/EvoHime/releases/tag/module-core-v0.0.000381). UI bundle tests, protocol/typecheck, build and publication passed in [run 36281043380](https://github.com/rkfsociety/EvoHime/actions/runs/36281043380) at `fec4ff3857d219574503ca320c855bf07af3b6b1`; no UI bundle source files changed between that SHA and the implementation SHA. UI bundle `0.0.000123` was published. Local Rust/npm tests and builds were not run; CI provided these checks.

## GitHub Public Repository Integration v1 (plan 189)

Checkout implementation adds schema v180 storage for up to 50 explicitly saved
public repositories, Core-owned anonymous GitHub REST reads, and a Settings
projection for repository metadata, open issues and pull requests. The client
uses only fixed HTTPS GET endpoints, disables redirects, bounds each response
to 512 KiB and the complete refresh to 25 seconds, and performs no request on
Settings open or local save. GitHub's issues endpoint can include pull requests,
so the adapter filters those entries and loads PRs from the separate pulls
endpoint ([GitHub REST issue endpoint](https://docs.github.com/en/rest/issues/issues)).
Unauthenticated public API access can be rate-limited by GitHub
([rate limits](https://docs.github.com/en/rest/using-the-rest-api/rate-limits-for-the-rest-api?apiVersion=latest)).

Implementation commit `3622c74088183c093d5b5b8c7bbf96f88f1f0daf` is local on
`main` and has not been pushed.

Source paths select Core and UI bundle release routing. Markers advanced to
Core `0.0.000382` and UI bundle `0.0.000124`. Local tests, builds, typecheck and
visual preview were not run under the implementation workflow. Static review
and `git diff --check` are the local evidence; exact-commit module workflows,
Rust documentation, module router and compatible release manifest remain
pending an authorized push. No push was performed for this checkout.

## Bounded Core/Electron Runtime Performance (plan 190)

Implemented locally on `main`: Core UTF-8 decoding validates borrowed bytes
before allocating the owned text and preserves lossy/UTF-16 behavior. Electron
shell diagnostics now use a redacted asynchronous queue bounded to 512 records
and 1 MiB, with serialized append/rotation, observable drops/failure state,
bounded shutdown flush, and separate main/updater JSONL files. Chat event scan
retains only compact boundary metadata; workflow polling advances through
`afterSequence`, merges pages by event sequence, waits for both projections,
and stops after terminal catch-up. No IPC, schema, durable data, or installed
client changes were made.

Local verification on Windows passed: targeted RAG decode test (1/1), Core
`cargo check --locked -p evohime-core`, `cargo fmt --all -- --check`, Electron
focused logger/workflow tests (16/16), full Electron suite (140 files, 702
passed, 4 skipped), `npm run typecheck`, `npm run check:protocol`, shell and
updater production builds, `npm run check:bundle`, documentation gate (106
tracked text files), and `git diff --check`. Skips are the existing gated
source-update E2E (2 tests) and two update-service scenarios.

No comparative performance run was available on the same pre-change fixture:
decode p50/p95, event-loop latency, logger peak queue bytes/drops under a fixed
load, transcript preparation and renderer cache peak were not measured. The
decode change structurally removes the temporary `Vec` copy before lossy
replacement; this is not presented as a measured speedup. Workflow tests prove
cursor pagination, non-overlap before timeout, terminal stop and timer cleanup.

Source changes advanced the module patch markers to Core `0.0.000385`,
shell-host `0.0.000110`, updater `0.0.000131`, and UI bundle `0.0.000131`.
`update-agent.yml` now selects the shared logger source path, and the shell-host
workflow already covers `src/main/**`. Task-only implementation commit
`99413adf8b671158afc98993e1e0accbd7f0f281` is local on `main` and has not been
pushed. Exact-SHA GitHub CI and module publication remain pending that push.

## Verified main baseline — 2026-11-11

На опубликованном main commit
`00d7980e8577c4ebb99d472745ffdd914fe976b4` подтверждены следующие exact-SHA
GitHub Actions результаты:

- Core workflow
  [43109221013](https://github.com/rkfsociety/EvoHime/actions/runs/43109221013)
  завершился `success`: прошли Windows format, tests для
  `evohime-core`, `evohime-context-budget`, `evohime-local-storage`,
  `evohime-model-gateway`, `evohime-permissions` и `evohime-tool-runtime`,
  Core clippy, release build и artifact upload. Linux headless CLI job также
  прошёл format, desktop IPC tests, release build, Core autostart и проверки
  private IPC endpoint. Публикация Core-модуля завершилась успешно.
- Module router
  [43109131847](https://github.com/rkfsociety/EvoHime/actions/runs/43109131847)
  завершился `success`; regression checks updater recovery и module router
  прошли, dispatch выбранных module workflows завершился успешно.
- UI bundle
  [43109217601](https://github.com/rkfsociety/EvoHime/actions/runs/43109217601)
  прошёл protocol check, typecheck, полный npm test, production build,
  packaging и публикацию.
- Shell host
  [43109213462](https://github.com/rkfsociety/EvoHime/actions/runs/43109213462)
  прошёл protocol check, typecheck, полный npm test, production build,
  package-from-build и публикацию.
- Совместимый release manifest
  [43113653996](https://github.com/rkfsociety/EvoHime/actions/runs/43113653996)
  завершился `success` и опубликовал fixed compatible set manifest.

Эти результаты подтверждают перечисленные CI gates для указанного commit;
они не являются доказательством реализации активного плана 180 и
184–188. Rust documentation workflow для этого SHA отдельно не засчитывается:
в доступном снимке его запуск оставался queued, поэтому rustdoc/doc-tests
здесь не отмечены как пройденные. Локальные проверки в этой сессии не
выполнялись.

## Core-owned A2A remote-agent bridge v1 - stage 1 (plan 180.1)

Implemented locally on `main`: bounded Core-owned A2A profile/card/delegation/capsule/task-binding contracts in `crates/evohime-core/src/external_agent_a2a.rs` with deterministic validation, SHA-256 hashing and typed state transitions, plus metadata-only persistence in `crates/evohime-local-storage/src/external_agent_a2a_store.rs` and migration `v181.rs` (schema v181). `ExternalAgentProtocolKind` gained a versioned `A2a` backend and `validate_preset` rejects wrong protocol versions or labels. Card claims never grant local capability; raw cards, headers, cookies, transcripts, tokens and raw objectives are never persisted or projected; ambiguous submit becomes `UnknownOutcome` with reconciliation only against the same task. No network access, discovery, inbound listener, second runtime or scheduler was introduced; those belong to stages 180.2-180.3.

Local verification on Windows passed: `cargo test -p evohime-core --lib external_agent_a2a` (9/9), `cargo test -p evohime-local-storage --lib a2a` (6/6, including migration v181), full `cargo test -p evohime-core -p evohime-local-storage` (1090 and 450 unit tests plus integration targets, 0 failures), `cargo fmt --all -- --check`, `cargo clippy -p evohime-core -p evohime-local-storage --all-targets -- -D warnings`, the workspace rustdoc `missing_docs` gate, Electron `npm run typecheck`, `npm run build`, `npm run check:bundle` and the full Electron suite (141 files / 713 tests passed, 1 file / 4 tests skipped). The full Core run exposed a pre-existing timing flake in `positive_model_timeout_still_applies` (1 ms timeout against a 20 ms sleep); the test now uses a 50 ms timeout against a 5 s sleep so an already-elapsed future cannot win the race. Source changes advanced the Core module patch marker to `0.0.000403` and the UI bundle marker to `0.0.000140`. Task-only implementation commits are local on `main` and have not been pushed; exact-SHA GitHub CI and module publication remain pending that push.


## Execution Trace Evaluation — exact-SHA baseline и следующий capture gate (2026-11-14)

Trace contract/evaluator implementation entered `main` in
`95287db59c3e630873555186a875d91ea04bbc43`. The verified pre-follow-up
baseline is `f034f3d82a07176fa17d58688b5b9e0f76ebd5b8`. Its exact-SHA GitHub
Actions evidence:

- Core module
  [43422822694](https://github.com/rkfsociety/EvoHime/actions/runs/43422822694)
  — Windows format, Core test build/tests, Clippy, release build and artifact
  publication passed; Linux headless CLI format, desktop IPC tests, release
  build, Core autostart and private IPC endpoint also passed.
- Rust documentation
  [43422744232](https://github.com/rkfsociety/EvoHime/actions/runs/43422744232)
  — documentation links/stale-reference gate, workspace rustdoc, strict
  public-library documentation and workspace doc-tests passed.
- UI bundle
  [43422827055](https://github.com/rkfsociety/EvoHime/actions/runs/43422827055)
  — protocol check, TypeScript typecheck, full npm tests, production build,
  package and module publication passed.
- Module router
  [43422744130](https://github.com/rkfsociety/EvoHime/actions/runs/43422744130)
  — updater-recovery and router regressions passed; selected module workflows
  were dispatched successfully.
- Compatible release manifest
  [43425158427](https://github.com/rkfsociety/EvoHime/actions/runs/43425158427)
  — fixed compatible manifest publication passed.

Published module releases verified for that baseline:
[Core 0.0.000411](https://github.com/rkfsociety/EvoHime/releases/tag/module-core-v0.0.000411),
[UI bundle 0.0.000144](https://github.com/rkfsociety/EvoHime/releases/tag/module-ui-bundle-v0.0.000144),
and [shell-host 0.0.000114](https://github.com/rkfsociety/EvoHime/releases/tag/module-shell-host-v0.0.000114).
The shell-host release was produced by
[workflow 43388011319](https://github.com/rkfsociety/EvoHime/actions/runs/43388011319)
on its own source commit; it is not represented as an exact-`f034f3d` run.

The current follow-up adds two validator regressions: empty traces now return
the typed incomplete-trace error instead of an event-limit error, and duplicate
effect ids are rejected. Core marker advances to `0.0.000412`; exact-SHA Core
and rustdoc CI for this follow-up remain pending until the new main commit is
processed. No release for `0.0.000412` is claimed here.

The original capture audit also found that the ordinary ToolAgent loop does not yet
write typed execution-ledger rows for every tool call; receipt-tracked terminal
events have no attempt id, while workflow attempt ids are not yet connected to
production typed-ledger writes. Stage 184.2 therefore remains blocked on
authoritative Core capture wiring, not on evaluator schema. No raw event payload
is copied into the trace and no second trace store is introduced.

184.2 follow-up (Core 0.0.000723, evals 0.0.6): standalone receipt capture
only. CI evidence pending for approved_terminal_execute_links_ledger_receipt_to_signed_receipts_v1
and receipt_trace_partitions_interleaved_attempts_and_rejects_missing_receipts.
Workflow dispatch checks pending CI in the same Core release:
workflow_dispatch_requires_a_linked_accepted_attempt and
workflow_dispatch_rejects_stale_duplicate_and_cross_node_links_atomically.
Workflow engine 0.0.14 and Core 0.0.000723 add retry and approval checks.
CI pending for retry_requires_the_entire_ordered_chain_and_matching_approval,
unknown_outcome_overrides_an_adapter_retry_hint and
composite_run_and_node_ids_cannot_share_approval.
Pending CI for approved_terminal_effect_is_unique_and_reopening_cannot_reissue_it,
run_effect_reconciliation_leaves_receipt_dispatch_to_its_owner and
matrix_assigns_distinct_attempts_before_dispatch_even_when_seeds_repeat.
The terminal linkage test also checks mismatched dispatch identities and
corrupt receipt envelopes. No evidence of remote mutations or observed
benchmark tool execution is claimed.

No local Rust tests, build, lint or literal `git diff --check` ran in this
execution: the runtime has no repository checkout and the public clone attempt
could not resolve GitHub. The pre-follow-up exact-SHA CI above is evidence only
for `f034f3d`; the new Core patch is pending its own CI. This documentation
records that distinction rather than carrying the baseline result forward.

## Plan 196 — Canonical Tool ID Lexicon Closure (2026-11-19)

План `196` (канонический лексикон `tool_id` с разделителем `_`, удаление
`provider_function_name` / `canonical_tool_call_name`, legacy-приём на входных
границах через `ToolRegistry::resolve_tool_id` и `resolve_tool_call_name`,
перенос контракта в [`architecture/capabilities.md`](architecture/capabilities.md)
и [`current-state.md`](current-state.md)) закрыт и удалён из `docs/plans/`.

Подтверждённые зелёные CI-запуски на ветке `main`:
- Core module [44493778497](https://github.com/rkfsociety/EvoHime/actions/runs/44493778497) (`success`)
- UI bundle module [44493782086](https://github.com/rkfsociety/EvoHime/actions/runs/44493782086) (`success`)
- Shell-host module [44493774333](https://github.com/rkfsociety/EvoHime/actions/runs/44493774333) (`success`)
- Rust documentation [44493686106](https://github.com/rkfsociety/EvoHime/actions/runs/44493686106) (`success`)
- Compatible release manifest [44496251576](https://github.com/rkfsociety/EvoHime/actions/runs/44496251576) (`success`)

## Plan 192 — Agent-facing Persistent Analysis Kernel Closure (2026-11-19)

Этапы `192.2–192.4` реализованы в исходниках:
- Core: `CoreKernelHost` подключён к `ToolRegistry::with_kernel_host` в
  `crates/evohime-core/src/main.rs` поверх общей с `IpcBridge` карты
  `analysis_kernels`; добавлены `session_init_lock`, `idempotency_key`
  кэширование, worker execution на Windows (`EVOHIME_LAUNCH_CONTEXT`),
  обновление `LimitExceeded`/`Crashed` в `AnalysisKernelStore` и остановка
  активных сессий задачи в `TaskCoordinator::stop_sessions_for_task`.
- IPC & UI: добавлена команда `ListAnalysisKernels` (tag `291`) в
  `evohime.desktop.proto`, маршрутизация `core.listAnalysisKernels` в
  `shell-bridge.ts`, обновлена и подключена в `OperationsPanel.tsx` панель
  `AnalysisKernelPanel.tsx` (только metadata, без значений объектов и путей).
- Локально подтверждены в `desktop/evohime-electron`: `npm run check:protocol`,
  `npm run typecheck` и `npx vitest run tests/analysis-kernel-panel.test.tsx`.
- Подняты release-маркеры: `release-versions/core.txt` (`0.0.000485`),
  `release-versions/ui-bundle.txt` (`0.0.0216`). Полные Rust/Windows CI сборки
  и публикация модулей выполняются в CI после push.
## Core-owned sensitive egress guardrails v1 (plan 181)

Implemented locally on `main`: the existing v1 guardrail now has detector pack
v1, metadata-only classification for email/credentials/private keys, phone,
Luhn cards, IBAN mod-97 and contextual tax identifiers, monotonic privacy
derivation before route selection, exact final payload evaluation and a
metadata-only schema v184. Provider/command/external decisions bind payload,
route/destination, policy and detector references; transforms produce a new
hash, approvals expose only categories/counts/reason codes, and unsupported
OCR/image/audio or remote sanitizer paths remain blocked. CI verification is
pending for this local commit; no claim of passing full Rust/IPC integration
or Electron checks is made here.

## Plans 199, 200, 201 — Живой архипелаг, сотовая архитектура и разделение Core/Hive (закрыты 2026-11-27)

Реализация подтверждена зелёными CI-прогонами на ветке `main` (`2026-11-26`):
- `Rust documentation`: [45904474998](https://github.com/rkfsociety/EvoHime/actions/runs/45904474998) (`success`)
- `module router`: [45904474806](https://github.com/rkfsociety/EvoHime/actions/runs/45904474806) (`success`)
- `core module`: [45904545331](https://github.com/rkfsociety/EvoHime/actions/runs/45904545331) (`success`)
- `hive module`: [45904548563](https://github.com/rkfsociety/EvoHime/actions/runs/45904548563) (`success`)
- `ui-bundle module`: [45904542295](https://github.com/rkfsociety/EvoHime/actions/runs/45904542295) (`success`)
- `compatible release manifest`: [45905760804](https://github.com/rkfsociety/EvoHime/actions/runs/45905760804) (`success`)

Зависимость `evohime-core -> evohime-hive` удалена; `evohime-core` зависит только от `evohime-hive-contract`. Временные файлы планов `199`, `200`, `201` удалены из `docs/plans/`.

## Plan 180 — Core-owned A2A Remote-Agent Bridge Closure (2026-11-27)

План `180` (`180.1–180.4`) полностью реализован и закрыт:
- Core & Storage: доработано сохранение созданных task bindings в SQLite при `a2a_register_task`, добавлен `recover_nonterminal_bindings_on_restart` при старте `IpcBridge`, `InputRequired`/`AuthRequired` разрешают переход в `UnknownOutcome` при восстановлении после рестарта, добавлены `fetch_card` и pre-check `Content-Length` в `A2aHttpTransport`.
- Electron IPC & UI: `shell-bridge.ts` и `shared/api.ts` пробрасывают `externalCodingAgentAdapter.a2aStatus`, `a2aProfileUpsert`, `a2aRefreshCard`, `a2aRegisterTask`, `a2aTransition`, `a2aReconcile`; `ExternalCodingAgentAdapterPanel.tsx` отображает bounded A2A-сводку без HTTP/auth в renderer. Попутно удалена неиспользуемая `shortRepositoryPath` в `OperationsPanel.tsx` (TS6133).
- Локально подтверждены: `cargo test -p evohime-local-storage --lib external_agent_a2a` (6/6), `cargo test -p evohime-core --lib a2a` (16/16, включая fake HTTP transport и IPC lifecycle/restart recovery), `npm run check:protocol`, `npm run typecheck`, `npx vitest run tests/external-coding-agent-adapter.test.tsx` (1/1).
- Обновлены `release-versions/core.txt` (`0.0.000556`), `release-notes/core.md` и `release-notes/ui-bundle.md` (`0.0.0295`). Временные файлы `docs/plans/180-*.md` удалены; полная сборка и публикация модулей выполняются в CI после push.

## Plan 191 — Tool surface hardening & Agent Skill Delivery Closure (2026-12-01)

План `191` (`191.1–191.4`) реализован и закрыт на ветке `main`:
- **Tool surface (`crates/tool-runtime`):** `BUILTIN_TOOL_COUNT = 97` (связан с `EXPECTED_TOOL_COUNT`), единый `dispatch_builtin`, явные валидные схемы без заглушек и без `action`-дискриминатора, добавлен мета-инструмент `skill_load` (`ToolRiskLevel::None`), добавлен regression-тест `all_registered_builtin_schemas_are_valid_explicit_and_action_free`.
- **Adaptive catalog & Prompt profile (`crates/evohime-core`):** курируемый fallback `CURATED_FALLBACK_CORE_SET` внутри авторизованной проекции, подключён process-local `SelectionCache` (`MAX_CACHE_ENTRIES = 256`, `cache_hit` в trace), системный промпт переведён на версионируемый `SystemPromptProfile` (`agent-system-prompt/v1`, `profile_hash` в `task.system_prompt_profile` trace), снято противоречие с fan-out.
- **Agent skill delivery (`crates/evohime-core`):** metadata-only discovery (`MAX_MODEL_SKILLS = 16`, `MAX_MODEL_SKILL_DESCRIPTION_CHARS = 256`, только `Valid` + `trusted` + grant-совместимые), прогрессивная загрузка `skill_load` (`MAX_SKILL_BODY_PROMPT_BYTES = 32768`, `effective_permissions`, typed отказы `SkillRegistryError`, durable trace `skill.loaded` с `skill_id`/`version`/`content_hash`/`cache_hit` без тела и секретов), заполнен `skill_context` в `core_coordinator_tasks`.
- **Release routing & closure:** `release-versions/core.txt` обновлён `0.0.000597` → `0.0.000598`, обновлены `release-notes/core.md` и канонические документы, удалены `docs/plans/191-*.md`.
- **Verification status:** локально выполнены статические проверки (`git diff --check`, проверка ссылок и границ диффа); полная сборка Rust/CI и публикация модуля `core` — `pending` (выполняются в GitHub Actions после push по правилу 4 `AGENTS.md`).

## Plan 207 — Стеклянный интерфейс оболочки (закрыт 2026-12-02)

Все этапы `207-1…207-4` реализованы в `desktop/evohime-electron` (`src/main/window.ts` и `src/renderer/src/styles.css`) без изменений Rust Core и IPC-протокола:
- Windows 11 Acrylic backdrop (`backgroundMaterial: 'acrylic'`, `backgroundColor: '#00000000'`) с fallback на сплошной фон для Windows 10 и других платформ;
- полупрозрачные токены тёмной и светлой тем, слой aurora `.shell::before` (`--aurora-1..4`), `backdrop-filter` для панелей, мелких поверхностей, всплывающих меню, модалок, карточек, сцены Улья и окна апдейтера.
- Подтверждено зелёными CI-прогонами на ветке `main`:
  - `shell-host module`: [46905173283](https://github.com/rkfsociety/EvoHime/actions/runs/46905173283) (`success`, включает изменения `window.ts` и окна апдейтера);
  - `ui-bundle module`: [46955688855](https://github.com/rkfsociety/EvoHime/actions/runs/46955688855) (`success`, `HEAD` `cc643f41`).
- Локально тесты и сборка не запускались (правило 4 `AGENTS.md`); проверены код, ссылки и `git diff --check`. Временные файлы `docs/plans/207-*.md` удалены.

## Plan 206 — Королева на каждый проект (закрыт 2026-12-02)

Реализация плана `206` (`206.1–206.4`: per-project миры Королевы, изоляция задач/допусков, цикл Pulse/Survey по всем проектам, удаление `eva_workspace_path`, миграция настроек, drain при удалении проекта и UI-дашборд по проектам) подтверждена зелёными CI-прогонами на ветке `main`:
- `hive module`: [46959888274](https://github.com/rkfsociety/EvoHime/actions/runs/46959888274) (`success`);
- `core module`: [46962872956](https://github.com/rkfsociety/EvoHime/actions/runs/46962872956) (`success`);
- `ui-bundle module`: [46955688855](https://github.com/rkfsociety/EvoHime/actions/runs/46955688855) (`success`);
- `shell-host module`: [46905173283](https://github.com/rkfsociety/EvoHime/actions/runs/46905173283) (`success`);
- `Rust documentation`: [46962743723](https://github.com/rkfsociety/EvoHime/actions/runs/46962743723) (`success`);
- `module router`: [46962743829](https://github.com/rkfsociety/EvoHime/actions/runs/46962743829) (`success`);
- `compatible release manifest`: [46964883445](https://github.com/rkfsociety/EvoHime/actions/runs/46964883445) (`success`).

Локально тесты и сборка не запускались (правило 4 `AGENTS.md`). Временные файлы `docs/plans/206-*.md` удалены.

## Core CI — baseline Core 914 (24.12.2026)

Exact published commit `06b46f9ff7e438d2aafbe4e54ab6df71aa14d611`, Core
[workflow 51586073269](https://github.com/rkfsociety/EvoHime/actions/runs/51586073269):
12m09s overall, all checks green. Windows release build 445s (job 494s);
unit test build 191s, execution 419s (1285 passed, harness 417.48s);
unit job 657s. Integration build 230s / execution 34s; support build
70s / execution 210s; Linux release 328s; lint 93s. Release cache full
match ~375 MB but all 18 local crates (17 dependencies and Core) rebuilt.
Unit cache full match ~421 MB; workspace caching disabled. Compiler cache
pilot remains opt-in due previously measured zero hits.

Plan 203.4 CI slice: retain unchanged local dependency artifacts, force Core
rebuild, assemble one unit test executable and run two disjoint exhaustive
shards with verified inventory, artifact SHA and total results; retain the
existing release/lint/integration/support/Linux checks. No published version
change for this CI-only slice. Cold and warm cache timing, total runner time,
test counts and cache size must be measured before claiming savings.

Initial CI-only validation 51590373730 revealed two concrete integration
problems before any shard ran: Cargo 1.100 returned a valid executable in a
layout other than the assumed target/debug/deps, and rust-cache's shared-key
overrides its additional key input (old key restored). The follow-up reads
Cargo's actual artifact and reported build directories, validates its relative
path and preserves it on the shard runner. The source fingerprint is included
via rust-cache's supported env-vars input, so it actually affects the
environment hash of the shared cache. No module was published by the failed
validation; test parity and speed still require the corrected run.

Corrected cold run [51592619049](https://github.com/rkfsociety/EvoHime/actions/runs/51592619049)
on `79404efd887704b7666d5abba58a1475e2f6543b`: all jobs green, module
publication skipped, compatibility manifest reused Core 914 and Computer
Use 0.0.15. Cargo emitted the actual harness under its new build layout;
one harness (1285 tests) built in 312s, upload 3s. Both shards verified the
same SHA/run/inventory: heavy 155 passed in 108.40s (1130 filtered), rest
1130 passed in 154.37s (155 filtered); zero failures/ignored/measured.
Test execution critical path reduced from 417.48s to 154.37s (63.0%);
cold release build 912s versus previous warm 445s, entire cold workflow 998s
(16:38), so overall speedup is not established yet. Cache misses expected
for new source key; unit cache saved 468239701 bytes and release cache saved
537934788 bytes. The next validation is a same-source warm measurement,
without changing module versions or modifying cache-key inputs.


Warm validation [51595851022](https://github.com/rkfsociety/EvoHime/actions/runs/51595851022)
on `1ca1c6648caafbf04a9f56f5fa81ce281fa804c4`: completed success,
11m11s overall versus 12m09s baseline (58s shorter). Unit build 161s,
heavy shard 155 passed in 163.86s, rest 1130 passed in 201.74s; no failed
or ignored, critical path down 51.7% relative to 417.48s. Both exact
source-keyed caches restored; release cache 537934788 bytes, unit cache
468239701 bytes. However the release build recompiled the same 18 local
crates and took 9m56s (previous 7m25s). There is no demonstrated release
compilation speedup; investigate Cargo freshness/cache behavior before
changing more cache settings. No product modules republished.


## Core 915 / Model Router 0.0.21 — managed-runtime migration (24.12.2026)

Exact source `28a33d4ee9a647f36b9ec5886e5da0470c677bf1`. Core
[51598808651](https://github.com/rkfsociety/EvoHime/actions/runs/51598808651):
1277/1277 unit tests (155+1122), all integration, support, lint,
Linux runtime and release checks passed. Model Router
[51598813169](https://github.com/rkfsociety/EvoHime/actions/runs/51598813169):
33 unit tests, 4 doctests, lint and release passed. Nine pure tests
moved out of Core, one Core and two router regression tests added.
Android APK build/native checks passed, with immutable 204 release retained.
The new source-keyed cold release build took 15m24s (cache miss); release
compilation acceleration is not established.

Actual public assets downloaded and matched published sizes and SHA-256:
Core 915 exe 70949888 bytes,
`6d228ae6a0c9c26117c4e41f433a0d194bcd595f01b129b645e0c5a153e8be05`;
manifest 756 bytes,
`ac3855723349db276cd7c191e98f7923a907058a505219b2d665f12fa8e8ab0b`.
Model Router 0.0.21 exe 3817984 bytes,
`cbc1e85015c4f8d5f726d294cd05f7f5a61ff2a11ac27841fbef013264e89e78`;
manifest 642 bytes,
`7f34dda6b7c75402c7d42d41847ff22a891de5fe62c43c97360fa95454812257`.
Compatibility
[51601784373](https://github.com/rkfsociety/EvoHime/actions/runs/51601784373),
actual version 0.0.1209, 19508 bytes,
`0a9b49ed87340d9a22097f1dfa61ea87e92733110dc2a5b6553ba878f80c94d6`,
exact generated_from, Core 915 and Model Router 0.0.21 entries matched
their downloaded manifests. Computer Use 0.0.15 unchanged.

### 2026-12-24 — managed browser candidate (plan 55)

Static source audit found the existing backend was unreachable from the
agent, IPC revisions were not enforced, and page-controlled DOM attributes
could spoof refs. The candidate adds the single typed Windows Core gateway,
shared scope/lease/revisions, isolated refs, bounded redacted preview and
authenticated pinned-public-IPv4 proxy. Regression cases cover scope,
revision, refs, backend IDs and injected fields, private URL/IP policy,
renderer projection and shell bridge. CI (Rust and Electron) must execute
them; **no local build or execution tests** under AGENTS.md.

Windows acceptance still required: two chats with separate live browsers,
user takeover blocks agent effects, return invalidates old refs, public page
navigate/snapshot/click/fill/select, same-origin and cross-site navigation,
private/loopback/redirect refusals, proxy failure with no direct fallback,
close/cancel/worker failure, and preview isolation. A real external form
submission requires the existing permission boundary; use a controlled
public test page, no credentials. Runtime and network claims are not yet
verified on a released Windows package.


### 2026-12-24 — visible native Windows control indicator

Computer Use 0.0.16, exact source `91d1a1a6dc6cdba1ca14cdf5daa0e3310d8f6e81`.
[51602384480](https://github.com/rkfsociety/EvoHime/actions/runs/51602384480):
21 unit tests, 4 doctests, lint and release passed; all four indicator
regressions passed. Published exe 826368 bytes, SHA-256
`240de2cecad8f41d3495b4e846d58c885a0fa8f4ba2e94b50a3d270224e82357`;
manifest 736 bytes,
`7212887b8a0281ed752f70fb170cb341583a645372d51b93c5882a44fa1eba28`.
Actual compatibility 0.0.1210 (19412 bytes, SHA-256
`4b856644c078e6102c9f9dc03c381366b649361f530b4471a5cb0c6ff199d775`)
from exact source includes this exe hash and unchanged Core 915 and
Model Router 0.0.21. Files downloaded and verified, no device acceptance
yet. Live visibility, focus and pointer pass-through remain to test.


### Managed browser CI correction — 24.12.2026

Initial candidate `54128e9d7e02955838c06e98c52c500a0e73cdea`:
UI Vitest shards 737 + 483 passed, 10 existing tests skipped; the
three preview and 24 network-policy tests all passed. Core lint
[159500915142](https://github.com/rkfsociety/EvoHime/actions/runs/51604429562/job/159500915142)
failed on one collapsible conditional in the new browser runtime and
three pre-existing test modules with production items below them,
reported by Rust/Clippy 1.101. Fix preserves the condition and moves
those test modules after production code instead of suppressing lint.
No change to browser effects or permission policy. CI and live Windows
acceptance pending; do not treat the blocked Core 916 as published.


Rust documentation [159500551150](https://github.com/rkfsociety/EvoHime/actions/runs/51604323546/job/159500551150)
also failed because reexporting the whole browser-session module exposed
the undocumented legacy constants. Export only the documented active
contract through the public facade; the retired tool IDs remain available
through the existing compatibility list and fail closed as before.

Electron parts of the initial candidate `54128e9d7e02955838c06e98c52c500a0e73cdea`:
Shell Host [51604439541](https://github.com/rkfsociety/EvoHime/actions/runs/51604439541)
and UI [51604434452](https://github.com/rkfsociety/EvoHime/actions/runs/51604434452)
passed tests, protocol, typecheck, build and publication. Real downloaded
Shell Host 0.0.000231 ZIP 165782063 bytes SHA-256
`c8c67869a407f07db99870c3cbdc65d9e3357b23dd8213ef7c4359ae7f201a35`;
manifest 852 bytes
`2defe78d096e9921b8030535501b4dac8a64b15f1163eefc42a9ee9edddfcc57`.
UI Bundle 0.0.0496 ZIP 825854 bytes
`aebc8b875ba943e1b2b903e72723d7600d649c7009955171d65d7ee44398b557`;
manifest 710 bytes
`694ce16f17a3c935a3b050080ad5624eb204b65300cb99e8da0ccef6851c9e5d`.
ZIP integrity verified, actual packaged Shell Host app.asar contains the
compiled authenticated proxy and browser status route, UI bundle contains
the compiled browser panel. No complete compatibility update until Core
and the entire release gate succeed.


Core support library tests
[159500915183](https://github.com/rkfsociety/EvoHime/actions/runs/51604429562/job/159500915183)
found a generic manifest invariant that previously excluded only app_*
from Linux support and incorrectly required the new Windows-only browser
to advertise Linux headless support (357 passed, 1 failed, 1 ignored).
The invariant now explicitly verifies that both app_* and managed browser
remain unsupported on Linux, while still requiring all other builtins
to declare headless or unverified Linux support.

Core unit shard results for the initial browser candidate: 155 heavy
tests passed in 143.70s and 1129 rest tests in 242.37s, 1284/1284,
zero failed/ignored. All seven new backend/session unit tests passed
(including request identity, exact revision and refs, and redacted traces).
Linux CLI runtime and integration passed. Shell Host full Vitest suite
1220 passed and 10 skipped (same inventory as the UI shards, not counted
twice). Core publication remains blocked by the lint/support/docs findings
above; the follow-up does not weaken the gates.

While Core 916 was blocked, compatibility workflow
[51606908942](https://github.com/rkfsociety/EvoHime/actions/runs/51606908942)
nonetheless published version 0.0.1211: actual downloaded manifest
19335 bytes, SHA-256
`d77f26f33850797f2e295f68af4b0094851c63f703d3d7619e34a3d717745730`,
generated from 54128e9d7e02955838c06e98c52c500a0e73cdea, contained Core
915 with newly published Shell Host 231/UI 496 and Computer Use 0.0.16.
This is a partial set, not a released agent-controlled browser. The
existing compatibility fallback when an expected module is missing
needs a coordinated-release audit; do not claim Core 916 was published.


## 2026-12-24 — Core 917 and coherent browser release

Commit `86cc496eb7fff6e3ca33de6d87944328e9f90519` passed the
module-router, Core, compatibility, Android, Pages and Rust documentation
gates. Core unit tests: 1284/1284 (155 heavy in 118.17s; 1129 rest in
156.16s), all seven new browser tests passed. Linux and integration,
lint, and support checks passed. Core cold build 14m26s: no verified
release-build speedup. Android APK 204 retained unchanged.

Downloaded Core 917 executable: 71463424 bytes, SHA-256
`1f3427b08599386a609586dcf23d4ac36caa4a43ed8ca2323b33e0f478342cfa`.
Its manifest: 864 bytes, SHA-256
`edfee39d4a27a575b7ab61fc3eb42693cacf43b788dd5c124846486b33ccd419`.
Downloaded compatibility 1212: 19447 bytes, SHA-256
`11c363a7066d5f3d74dee726c22438e77b69376e68e14eb9aca8572c2628964b`,
source commit matches exactly, Core 917, Shell Host 231, UI 496,
Computer Use 16 match published module and artifact metadata.
Router [51607408693](https://github.com/rkfsociety/EvoHime/actions/runs/51607408693),
Core [51607529443](https://github.com/rkfsociety/EvoHime/actions/runs/51607529443),
compatibility [51610376814](https://github.com/rkfsociety/EvoHime/actions/runs/51610376814).
Physical Windows browser acceptance is still pending.

## 2026-12-24 — prevent incomplete compatibility publication

The observed compatibility 1211 contained Core 915 even though its
source commit expected Core 916. The publication contract now selects
only exact public versions from the checked-out version files, defers
incomplete automatic publication, and rejects incomplete explicit
publication and stale checkouts. Router stops before publishing on any
failed child workflow. The fixed manifest is checked again for exact
component IDs, versions, tags and source SHA before mutation. Fixtures
cover absent/older/draft/prerelease releases, rollback, duplicate
components, mixed Core/Shell versions and incorrect source SHA. The
existing integrity/bootstrap checks and verified alias retirement
remain intact. CI evidence for this change is pending; no module
versions changed.


Exact publication gate: [11b778ea](https://github.com/rkfsociety/EvoHime/commit/11b778ea1a44f3e48fbf32b5f9b4e27dbd39fb0e),
all six runs green, including router 51611879099 (new fixtures),
manifest 51611993084, Rustdoc 51611879241, Pages 51611879147,
cleanup 51612324828 and 51613049884. Compatibility 1213 alias and
versioned release downloaded and compared byte-for-byte; 19447 bytes,
SHA-256 `c64e192a32cbf7202f80914534df03fdf9b03c90a9b7376308c5fd6379ce73d6`.
All 25 component IDs, versions, tags and source SHA match exactly.
The previous compatibility version was retired after verification.

## 2026-12-24 — measure Cargo fingerprint invalidation

Cache restoration alone did not demonstrate faster compilation:
the earlier warm build restored its workspace cache but rebuilt local
dependencies. Add Cargo fingerprint INFO logging to the existing unit
build and Windows release build steps only. No profile, cache key,
input timestamps or module versions change in this diagnostic. The
next validation-only Core run will identify concrete dirty reasons
before modifying cache invalidation. Do not equate cache-hit with
compiler reuse; measurement is pending.


Core CI diagnostic commit `7a3fbd5ee7b98170e8357ae85325d291345e0b59`:
all seven exact workflows succeeded. Automatic validation-only Core run
[51613664908](https://github.com/rkfsociety/EvoHime/actions/runs/51613664908)
built unit tests in 5m13s and release in 14m19s; both were cache misses.
The local dependency cache key changed from 9de5f3079261 to d99980774a21
after unrelated publication script changes. The current key includes all
tracked scripts. This demonstrates unnecessary cold invalidation, not
mtime-related dirty reasons on a warm cache. No release-speed improvement
is claimed; the warm run is pending.

## 2026-12-24 — Windows autonomous Hive live test and map repair

Physical Core 917 binary matched the published SHA-256. User started
the autonomous Queen without providing a task in SweetColony. At 17:35:06
two researchers started and returned accepted results after 58.554s
and 89.777s; architect accepted at 17:37:10. Window closed (not full
app exit); same Core and Hive processes remained alive, next independent
Pulse started 17:38:44. The Queen selected deterministic generation tests.
Remote main independently verified at
[ec358f12](https://github.com/rkfsociety/SweetColony/commit/ec358f12ef996a8b4ed7f10158a9c1b914e502a6).
Only app/build.gradle.kts and PicturesTest.kt added/changed; execution
of the published tests and CI were not independently confirmed. Third Pulse
started, and by 17:55:52 there were 98 model responses, 124 tool starts,
1 428 115 total tokens and no reported provider request errors. Model
efficiency and repeated survey/bootstrap remain open; this is not a
full-exit, 8/24h or device-reboot test.

Screenshot evidence revealed a Docs-only project map even though the
checkout contained an Android app, plus a clipped Hive settings modal.
The scanner fallback now runs before adding the docs candidate; bounded
depth includes nested Java/Kotlin source packages and Gradle fingerprint
inputs. The live view removes decorative roads, retains evidence-based
links/pulses, and renders settings in a viewport-bounded portal with
responsive permission groups. Missing redacted autonomous goals are
labeled as a started autonomous cycle, not an unavailable manual goal.
Regression fixtures added; CI and physical acceptance pending.


## 2026-12-24 — Core 919 release and measured cache follow-up

Corrected CI commit `c6feb9be455e02ccdd981b44cdaeac9c4e501e78`: all ten
blocking workflows succeeded. Compatibility 1215 alias and versioned asset
match (19469 bytes, SHA-256
`f4ffdf8f77ca14bdaef13158acfe01681b7610a7f62d614ad4f984465f4aa663`);
all 25 versions match the source, and Core 919, Hive 165, Computer Use 18
and UI bundle 497 manifest/artifact bytes independently matched published
SHA-256 and sizes. Physical UI and hover acceptance remain separate.

The first cold build [51623775542](https://github.com/rkfsociety/EvoHime/actions/runs/51623775542)
compiled unit tests in 3m32s and release in 13m01s. Corrective build
[51628625738](https://github.com/rkfsociety/EvoHime/actions/runs/51628625738)
used the same dependency key `facb084d64e1`, exact cache hits in both Windows
jobs, and took 3m03s and 6m03s respectively. This is a real observation of
shorter build steps across related but different commits, not a controlled
same-SHA comparison. All 18 local dependency crates compiled again; no
Cargo INFO dirty reason appeared, so workspace artifact reuse is still
unproved.

The next cache contract includes `contracts/` (notably the receipts limits
build-script input) and excludes unrelated release/maintenance scripts;
only the cache helper and its regression test remain script inputs. The
source-keyed dependency set, partial-hit cleaning, mandatory fresh Core build,
two exhaustive test shards and release checks stay unchanged. New read-only
probes count local library and fingerprint artifacts after cache restore,
after cleaning and after compilation, distinguishing missing artifacts from
Cargo freshness decisions. No timestamp rewriting or local build/testing.
The new key and probe are pending CI; no additional speedup is claimed.

The first v2 validation unit job 159590660377 finished in 4m50s on a cold
cache, but its built probe incorrectly showed zero local dependency artifacts.
The actual harness path was `debug/build/evohime-core/<hash>/out/...`, confirming
Cargo 1.101 uses the unit-based build-dir layout described in the
[Cargo layout reference](https://doc.rust-lang.org/stable/nightly-rustc/cargo/compiler/layout/index.html).
The probe now supports both legacy flat and current unit layouts. A zero from
the old probe is not evidence that the workspace cache lacked artifacts.
The router regression also expected the old workspace-v1 literal; update it
to v2 and assert all six probe invocations, retaining every cache-isolation
and publication gate. CI confirmation and an exact-key warm measurement remain
pending.
