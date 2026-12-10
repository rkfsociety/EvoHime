# Технический аудит возможностей EvoHime

> Выборочный аудит по прочитанному коду checkout. Это не утверждение о полном отсутствии функций: все непроверенные области так и помечены. Ссылки — файл и номера строк на момент аудита.

## 1. Карта проекта

### Точка входа и agent loop

Core содержит исполнитель цикла в `crates/evohime-core/src/core_agent_execution.rs`: предел итераций и режим финального ответа — строки 603–612, основной цикл — 2826–2852, обработка набора tool calls — 3190–3324, запись assistant/tool сообщений — 3856–3954. Модельный результат проверяется на tool calls, вызовы фильтруются от повторов/по бюджетам, затем tool observations добавляются в историю; точная ветка возврата каждого вида ошибки модели не проверена в рамках выборки.

### Tools

Реестр хранит стабильный id, описание, права и timeout (`crates/tool-runtime/src/registry.rs:136-147`), а manifest публикует id/description/input schema (`registry.rs:149-173`); bootstrap регистрирует builtin определения (`registry.rs:374-412`). Core раскрывает для модели найденные tools через `tool_search` (id/description) и `tool_describe` (schema, permissions, side effect, approval): `crates/evohime-core/src/core_agent_execution.rs:4281-4335`; сами descriptions — `crates/tool-runtime/src/tools/meta.rs:6-20`. Ниже перечислены tool ID, назначение по описаниям и места объявления; схема каждого вызываемого инструмента берётся через tool_describe, полный список формируется динамически из authorized catalog, поэтому список может зависеть от разрешений.

| Tool ID (где определён) | Назначение и model-facing описание (сжатое) |
|---|---|
| `run_agent`, `hive_delegate_agent`, `hive_register_role` (`tools/agent.rs:6-17`) | Бюджетный read-only субагент; делегирование Hive-роли; регистрация специализированной роли/сектора. |
| `run_analysis` (`tools/analysis.rs:16-18`) | Ограниченный расчёт в Core Analysis Kernel: JSON parse/select, CSV summary, object_put; без FS/network/shell/credentials. |
| `read` (`filesystem.rs:7-14`), `write` (`write.rs:7-14`), `edit` (`patch.rs:7-17`), `grep` (`search.rs:10-18`), `glob`, `list_dir` (`list.rs:9-25`) | Чтение UTF-8 файла; запись; unified diff/exact-text patch; текстовый поиск; glob-поиск и plain directory listing. |
| `file_delete`, `file_move`, `file_copy`, `file_stat`, `mkdir` (`filesystem_advanced.rs:14-21,88-95,143-150,276-283,362-368`) | Удаление, перемещение, копирование, просмотр метаданных, создание каталога; model-facing schema/description публикуются в manifest и раскрываются через `tool_describe` (`registry.rs:149-173`, Core `core_agent_execution.rs:4314-4335`); буквальные строки каждого описания не перечислены. |
| `archive_create`, `archive_extract`, `archive_list`, `archive_read` (`archive.rs:17-24,152-158,446-464`) | Создание/распаковка tar.gz или zip, просмотр списка и чтение содержимого архива. |
| `bash`, `shell`, `run_script` (`shell.rs:18-28`, `command_shell.rs:24-37`, `script.rs:12-21`) | Запуск allow-listed программы напрямую в workspace с bounded output/cancellation; командная строка оболочки платформы (PowerShell на Windows, `sh` на других системах) через временный скрипт; выполнение существующего workspace script только разрешённым interpreter. |
| `cargo_build`, `cargo_test`, `cargo_fmt`, `cargo_clippy`, `cargo_check` (`cargo.rs:17-24,91-98,171-178,235-242,302-309`) | Специализированные команды Cargo для build/test/format/lint/check. |
| `git_status`, `git_diff`, `git_commit`, `git_pull`, `git_push`, `git_log`, `git_show`, `git_blame`, `git_list_changed_files` (`git.rs:11-93`) | Статус/изменения/история/публикация Git; descriptions объявлены рядом с каждым id. |
| `git_branch_list/create/switch/delete`, `git_merge/reset/revert/cherry_pick/rebase`, `git_tag_list/create/delete`, `git_stash_list/push/pop/apply/drop`, `git_remote_list/add/remove` (`git_advanced.rs:14-694`) | Управление ветками, интеграцией изменений, tags/stash/remotes; точные аргументы доступны в schema. |
| `git_worktree_create/remove/preflight` (`git_worktree.rs:9-21`) | Создание/удаление Core-owned task worktree и preflight проверки. |
| `app_open`, `app_list` (`app.rs:14-23`); `web_fetch` (`http.rs:10-13`) | Открытие разрешённого приложения/список доступных приложений; HTTP для API/JSON/XML/raw response. |
| `browser_open_page`, `browser_extract` (`browser.rs:10-26`) | Открытие страницы и извлечение CSS-selected элементов; persistent `browser_session_*` в `browser_session.rs:12-59` помечены retired для каталога (см. текущий-state цитату `docs/current-state.md:1097-1099`). |
| `archive_*` см. выше; `image_generate` (`image_generation.rs:8-14`) | Генерация изображения только по явной просьбе пользователя через выбранную Settings модель. |
| `memory_search` (`memory.rs:6-14`), `tool_search`, `tool_describe`, `skill_load` (`meta.rs:6-24`) | Поиск структурированной памяти; поиск/описание авторизованного каталога; загрузка trusted workspace skill после discovery. |
| `goal_create`, `goal_verify` (`goal.rs:7-21`) | Создание chat-scoped Core Goal и подтверждение критерия по Core-confirmed observation. |
| `workflow_get_catalog`, `workflow_start`, `workflow_get_status`, `workflow_cancel` (`workflow.rs:7-13`) | Получение каталога workflow, запуск, статус и отмена. |
| `mcp_discover`, `mcp_call` (`mcp.rs:9-20`) | Список разрешённых tools MCP серверов и вызов выбранного MCP tool. |
| `sqlite_inspect`, `sqlite_schema`, `sqlite_query` (`sqlite_inspect.rs:6-24`) | Просмотр SQLite базы/схемы и ограниченный запрос; точные descriptions объявлены константами того же файла. |
| `logs_tail`, `logs_grep` (`logs.rs:12-30`) | Чтение последних N строк и поиск по логам. |
| `eva_workspace_read_file`, `eva_workspace_write_file`, `eva_workspace_run_command`, `eva_workspace_git_status/diff/commit/push` (`self_development.rs:46-61,643-675`) | Self-development операции, доступные только в отдельном разрешённом профиле/checkout; descriptions в tool catalog для этой группы здесь не проверены. |

Tool call/result представлены структурами gateway `crates/model-gateway/src/tools.rs:112-120`; provider сериализует их в `providers/literouter.rs:878-925,1049-1072`. Таблица представляет исходники с найденными ID, но не гарантирует, что каждый ID включён в любой текущий model catalog.

### Провайдеры и модели

Абстракция и capability `tool_calling` объявлены в `crates/model-gateway/src/lib.rs:169,1006`; контракты провайдеров/способностей — `provider_contract.rs:57-57,1202`. В workspace есть адаптеры OpenAI-compatible, OpenAI Responses, LiteRouter, Ollama, Cloudflare, local и mock (`crates/model-gateway/src/providers/`). Выбор/маршрутизация находятся в `routing_catalog.rs`, `routing_policy.rs`, `routing_runtime.rs`; конкретное полное правило выбора модели не проверено. Tool-call parse путь LiteRouter — `providers/literouter.rs:1049-1072,1520-1548`. Retry/backoff и rate-limit обработка реализованы в `retry.rs:319-350`, а вызовы повторов в gateway/provider — `lib.rs:1492-1552,1626-1637` и `providers/literouter.rs:382-421`. Gateway/provider имеют streaming API (`lib.rs:1036-1055,1321-1364`, `providers/mod.rs:578-598`), но доставка progress до UI, timeout политика и обработка каждой категории API ошибок не проверены.

### Контекст, права и наблюдаемость

Системный prompt — версионируемый профиль с hash и условными секциями; он задаёт автономность, allowlist, list_dir-first, последовательность изменений, evidence и approval (`crates/evohime-core/src/core_prelude.rs:754-775,777-848,858-872`). Контекстный planner использует token target/soft/hard limits, estimator, compression/summarizer и ledger (`context_budget.rs:14-29,43-65`); tool-pair integrity — строки 611-656,706-707,821-835. Память: есть `memory_search` с query/limit и backend stub в tool-runtime (`crates/tool-runtime/src/tools/memory.rs:6-25`), но полный durable lifecycle не проверен. Файловые read/write/patch ограничены workspace и permission (`tools/filesystem.rs:30-59`, `tools/write.rs:7-22`, `tools/patch.rs:7-29`); bash получает ShellExecute, deadline/output cap и cancellation (`tools/shell.rs:18-50`); approval/error типы — `registry.rs:24-77`. Конфигурация provider secrets/settings и наблюдаемость документированы `docs/agent-reference.md:108-123`; structured logs ротируются по 32 MiB сегментам и сохраняются 14 дней (`crates/evohime-core/src/logging.rs:13-25,68-100`).

## 2. Чек-лист

| # | Статус | Evidence и краткая оценка |
|---|---|---|
| 1 | есть | `core_agent_execution.rs:3190-3324,3884-3954`, `recovery.rs:18-61,63-96`; нормализуются tool calls и ошибки, выдаётся recovery hint, результат добавляется обратно в историю. |
| 2 | есть | `tool-runtime/src/registry.rs:1606`; существует `execute_parallel`, конкретная политика параллельности не проверена. |
| 3 | есть | `core_agent_execution.rs:603-612,2826-2852,3281-3290,3311-3324`; ограничение итераций и детект повторов. |
| 4 | есть | `context_budget.rs:1-9,14-29,43-65,611-656`; planner формирует bounded loadout с token limits, compression/summarizer, estimate fallback и ledger, сохраняя пары tool-call/result. |
| 5 | частично | `core_agent_memory.rs` и crate `evohime-rag-memory` обнаружены; устойчивость и политика межсессионного recall по коду не проверены. |
| 6 | частично | Есть planner/model planning и child flows (`core_agent_context.rs:888-962`), плюс Core Goal API (`tool-runtime/src/tools/goal.rs:7-21`); generic todo/checklist planning workflow end-to-end не проверен. |
| 7 | есть | `tools/filesystem.rs:7-24,30-36`, `tools/search.rs:10-18`, `tools/list.rs:9-25`, `tools/patch.rs:7-29`; bounded line-window read, grep/glob/list_dir и hash-guarded unified/exact-text edit поддерживаются. |
| 8 | частично | `tools/shell.rs:25-28,40-50`, `tools/script.rs:97`; есть deadline/cancellation и output cap, фоновые процессы и поведение при превышении лимита полностью не проверены. |
| 9 | частично | Retry/backoff и status classification: `model-gateway/src/retry.rs:319-350`; retries в gateway `lib.rs:1492-1552,1626-1637`; provider rate-limit handling `providers/literouter.rs:382-421`; универсальная fallback-политика между всеми провайдерами не проверена. |
| 10 | частично | Gateway/provider stream API есть (`model-gateway/src/lib.rs:1036-1055,1321-1364`, `providers/mod.rs:578-598`) и tool progress channel описан в `tool-runtime/src/registry.rs:79-123`; отображение событий прогресса в UI не проверено. |
| 11 | частично | `recovery.rs:18-61,63-126`, `core_agent_execution.rs:3281-3324`; ошибки классифицируются и дают восстановительные подсказки, восстановление полной задачи после падения процесса не проверено. |
| 12 | частично | `tool-runtime/src/registry.rs:24-55,63-77,110-123,1452-1547` и `sandbox.rs`; есть typed approval, denial и workspace sandbox, но полные границы изоляции и секретный путь не проверены. |
| 13 | частично | Генерация изображения поддерживается (`tool-runtime/src/tools/image_generation.rs:8-14`) и provider contract имеет image output capability (`model-gateway/src/providers/mod.rs:550-565`); image/audio input processing не проверена. |
| 14 | есть | Делегирование описано `tool-runtime/src/tools/agent.rs:6-24`, planning/child calls есть в `core_agent_context.rs:888-962`, child budgets и исполнение — `child_executor.rs:485-507,840-841`; субагенты поддерживаются с ограничениями. |
| 15 | частично | В core видны тестовый модуль `core_tests.rs` и тесты в `core_agent_execution.rs`; охват всей системы, CI и типовые границы не проверены. |

## 3. Пробелы аудита и приоритеты

1. **Каталог инструментов раскрывается постепенно, а статический список сам по себе не гарантирует доступность в конкретном run** — агент должен искать id и запрашивать schema через meta-tools; при ошибочном discovery он может не найти подходящий инструмент. **Критичность: medium.** Сохранить динамическую модель, но улучшить примеры/синонимы и проверять discoverability тестами (`crates/evohime-core/src/core_agent_execution.rs:4281-4335`, `crates/tool-runtime/src/tools/meta.rs:6-20`).
2. **Не подтверждён полной проверкой интеграционный путь recovery hint после каждого класса tool/provider ошибки** — например, при конфликте patch модели нужны причины и исправимые поля, при timeout — предложение сузить запрос. **Критичность: medium.** Добавить end-to-end тесты маппинга и следующего turn; уже определены нормализованные failure kinds и hints (`crates/evohime-core/src/recovery.rs:18-47,63-126`).
3. **Streaming API подтверждён, но доставка прогресса до UI не проверена** — длинный ответ/команда может отображаться без ожидаемых промежуточных обновлений; пример: большой анализ проекта. **Критичность: medium.** Проследить provider stream и `ToolProgress` через Core IPC до renderer и добавить E2E evidence (`crates/model-gateway/src/lib.rs:1036-1055,1321-1364`, `crates/tool-runtime/src/registry.rs:79-123`).
4. **Командный запуск ограничен, но фоновые долгоживущие jobs не подтверждены** — ограниченный вызов может завершиться по timeout, если задача дольше лимита; пример: длительная индексация или сборка. **Критичность: medium.** Проверить поддержку durable background jobs и явно раскрыть ограничения timeout/output cap в `crates/tool-runtime/src/tools/shell.rs:25-50`.
5. **В этой выборке не прослежены end-to-end чтение/запись долговременной памяти между сессиями** — продолжение задачи в новом чате может потребовать повторного восстановления фактов. **Критичность: medium.** Проверить memory backend и сценарии durable recall в `crates/evohime-core/src/core_agent_memory.rs` и `crates/evohime-rag-memory` и добавить тест сессия→сессия.
6. **Retry/backoff реализованы, но универсальный межпровайдерный fallback не проверен** — после исчерпания retry временная ошибка может остановить задачу; пример: провайдер недоступен. **Критичность: medium.** Проследить routing failover end-to-end и покрыть исчерпание/переход маршрута тестами (`crates/model-gateway/src/retry.rs:19-28,319-350`, `lib.rs:1492-1552`).
7. **Контекстный бюджет и summarizer реализованы, но качество сохранения ключевых фактов в long-run не проверено** — сжатие может убрать нужное для продолжения решение; пример: длинная многоэтапная сессия. **Критичность: medium.** Добавить benchmark сценарии с измеряемым recall важных фактов поверх существующего planner/ledger (`crates/evohime-core/src/context_budget.rs:14-29,43-65`).
8. **В этой проверке не доказана end-to-end безопасность sandbox и секретов** — отсутствие полной проверки нельзя считать отсутствием защиты; пример риска — команда/контекст с чувствительным выводом. **Критичность: high (не security blocker без подтверждённой уязвимости).** Провести focused review и тесты границ в `crates/tool-runtime/src/sandbox.rs`, `tools/shell.rs` и secret redaction.
9. **Подтверждён image generation, но не анализ мультимодального входа** — из этого evidence нельзя заключить, что агент понимает приложенный скриншот или аудио. **Критичность: medium.** Сверить provider input capabilities и IPC payloads; публиковать модели поддерживаемые modality (`crates/evohime-core/src/core_agent_execution.rs` image path требует отдельной проверки; output contract `crates/model-gateway/src/providers/mod.rs:550-565`).
10. **Child delegation поддерживается, но надёжность возобновления после сбоя процесса и сверки дочерних результатов не проверена** — сложная задача может потребовать ручного продолжения при interruption. **Критичность: medium.** Проверить durable state/replay и добавить integration coverage для cancel/restart в `crates/evohime-core/src/child_executor.rs` и `core_agent_execution.rs:3879-3954`.

## 4. Итог

### Топ-10 улучшений по impact/effort

1. Тестировать `tool_search`/`tool_describe` и authorized schema discovery (высокий impact / низкий effort; `core_agent_execution.rs:4281-4335`).
2. Сквозные тесты нормализованной tool error → recovery hint → следующий model turn (высокий / средний; `recovery.rs:18-126`).
3. UI-visible progress для provider stream и долгих tools (высокий / средний; gateway stream + IPC).
4. Измерять recall ключевых фактов после context compression (высокий / средний; `context_budget.rs:14-29,43-65`).
5. End-to-end тест долгого background job, cancellation и восстановления (средний / высокий; Core/runtime jobs).
6. Документировать и тестировать межпровайдерный fallback после retry budget (высокий / средний; `model-gateway/src/retry.rs`, routing).
7. Durable-memory сценарии между чатами с источниками/ограничениями recall (средний / средний; Core memory backend).
8. Проверить границы sandbox и redaction для команд/tool inputs (высокий / средний; tool-runtime policies).
9. Опубликовать machine-readable provider/model capability matrix включая image input/output (средний / низкий; model gateway).
10. Сохранить текущие сильные механизмы защиты и покрыть regressions tool-pair integrity / loop guards (высокий / низкий; `core_agent_execution.rs`, `context_budget.rs`).

### Что уже сделано хорошо

В цикле есть iteration ceiling и защита от повторных вызовов (`core_agent_execution.rs:603-612,3281-3324`); registry предоставляет параллельное исполнение и durable approval API (`tool-runtime/src/registry.rs:1452-1606`); gateway отслеживает бюджет tool calls (`model-gateway/src/routing_runtime.rs:64-107,300-305`); контекст сохраняет целостность tool-call/result пар (`context_budget.rs:611-656`).

### Что нужно мне как модели

Нужны каталог tools с назначением и разрешениями плюс своевременное `tool_search`/`tool_describe`; система действительно даёт staged catalog и schema (`core_agent_execution.rs:4281-4335`, `tools/meta.rs:6-20`). Системный prompt имеет версионируемые секции автономности, allowlist, list_dir-first, последовательности изменений и approval (`core_prelude.rs:754-775,777-848,858-872`); дальнейшая польза — сохранить эти инструкции компактными и непротиворечивыми. Ошибки уже имеют категории и recovery guidance (`recovery.rs:18-47,63-126`); модели важно получать типизированную причину, безопасную диагностику и указание, допустим ли retry. Полезны UI progress и capability matrix с provider/model modality; путь отображения до renderer не проверен.

## Ограничения проверки

Это выборочный аудит исходников и схем tools, а не полное ревью каждого handler. Приведены ID, которые удалось подтвердить поиском констант; отдельные families сгруппированы, некоторые literal descriptions помечены не проверенными, а доступность ID зависит от authorized catalog. Локальные сборки и тесты не запускались: правила workspace их запрещают. Никакие conclusions об отсутствии функциональности не делаются только по пустому поиску.
