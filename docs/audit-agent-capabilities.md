# Технический аудит возможностей агента EvoHime

Дата: 2026-12-06. Это выборочный аудит по фактически прочитанным документам и изученной карте исходников. Код agent loop, tool registry и provider runtime в рамках этого прохода не читался целиком; там, где нет достаточного подтверждения, указано «не проверено», а не делается вывод об отсутствии реализации. Сборки и тесты не запускались. [docs/agent-tool-playbook.md:168-171; docs/agent-reference.md:14; Cargo.toml:1-39]

## A. Карта проекта

- **Agent loop:** документация описывает Core как место, где канонический tool ID попадает в журнал, receipt и provider request, а также правила дедупликации повторных мутирующих вызовов. Точная точка входа, dispatch и возврат tool result в последующий model turn по исходникам не проверены; в карте исходников есть `core_agent_execution.rs`. [docs/agent-tool-playbook.md:56-60; docs/agent-tool-playbook.md:154-157; glob: crates/evohime-core/src/core_agent_execution.rs]
- **Каталог инструментов:** playbook перечисляет IDs `read`, `write`, `edit`, `grep`, `glob`, `bash`, `web_fetch`, `git_*`, `cargo_*`, `memory_search`, `goal_*`, `workflow_*`, `browser_*`, `archive_*`, `logs_*`, `mcp_call`, `run_agent`, `run_script`; даёт форматы аргументов и некоторые ограничения. Место фактического объявления, полный перечень и model-facing descriptions/schemas в реализации не проверены. [docs/agent-tool-playbook.md:8-12; docs/agent-tool-playbook.md:28-53; glob: crates/tool-runtime/src/tools/]
- **Провайдеры/модели:** Cargo workspace включает model-gateway, adapters и router. Их файлы найдены, но конкретные адаптеры, routing, retries, таймауты, rate limiting, streaming и ошибки не проверены чтением реализации. [Cargo.toml:6; Cargo.toml:30-32; glob: crates/evohime-model-adapters/src/lib.rs; glob: crates/evohime-model-router/src/lib.rs]
- **Контекст:** в исходниках обнаружены context budget, контекст агента, compression и memory компоненты. Алгоритм system prompt, выбор и обрезка истории, суммаризация, tokenizer/token accounting и постоянная память по исходникам не проверены. [Cargo.toml:3; glob: crates/evohime-core/src/core_agent_context.rs; glob: crates/evohime-core/src/content_aware_context_compression.rs; glob: crates/evohime-core/src/context_budget.rs; glob: crates/evohime-core/src/core_agent_memory.rs]
- **Файлы/команды:** документированы workspace-relative пути, файловые операции, ограничения glob, bash, allow-list `run_script`, режим `Ask` для `ScriptExecute` и запрет inline script code. Реальный enforcement sandbox/permissions, resource limits и command timeout по исходникам не проверены. [docs/agent-tool-playbook.md:26-27; docs/agent-tool-playbook.md:62-72; docs/agent-tool-playbook.md:141-146]
- **Конфигурация, логи и наблюдаемость:** справочник описывает SQLite `events.db`/`settings.db`, модельные и audit JSONL-журналы, расположение логов и обработку ключа провайдера через safeStorage/DPAPI. Кодовая реализация конфигурации и redaction не проверена. [docs/agent-reference.md:108-123]

## B. Чек-лист (ровно 15 пунктов)

1. **Надёжный tool loop — частично.** Документированы canonical IDs и дедупликация повторного мутирующего вызова; полный round-trip tool result → модель по реализации не проверен. [docs/agent-tool-playbook.md:56-60; docs/agent-tool-playbook.md:154-157]
2. **Параллельные вызовы — не проверено.** Playbook и карта execution-файлов изучены, но фактический параллельный dispatcher не читался. [glob: crates/evohime-core/src/core_agent_execution.rs]
3. **Лимит итераций — не проверено.** По прочитанной документации фактический предел model/tool turns и поведение при достижении лимита не установлены. [docs/agent-tool-playbook.md:148-157]
4. **Обрезка контекста и токены — частично.** Найдены context budget и compression компоненты; алгоритмы, tokenizer и поведение при превышении окна не исследованы. [glob: crates/evohime-core/src/context_budget.rs; glob: crates/evohime-core/src/content_aware_context_compression.rs]
5. **Долговременная память — частично.** Документация подтверждает отдельную базу/индекс проекта, но lifecycle записи и извлечения агентной памяти не прослежен. [docs/agent-reference.md:110-113; glob: crates/evohime-core/src/core_agent_memory.rs]
6. **Планирование — частично.** Упомянуты workflow-инструменты и workflow crate; продуктовый planning loop в коде не проверен. [docs/agent-tool-playbook.md:10-12; Cargo.toml:25]
7. **Файловые операции — есть (документированный интерфейс).** Описаны read/write/edit и безопасное изменение через expected_hash; внутренняя реализация не аудирована. [docs/agent-tool-playbook.md:28-35; docs/agent-tool-playbook.md:159-166]
8. **Выполнение команд — частично.** Описаны bash, allow-list run_script, Ask и запрет inline-кода; runtime enforcement не проверен. [docs/agent-tool-playbook.md:69-72; docs/agent-tool-playbook.md:141-146]
9. **Retries/rate limit/fallback — не проверено.** Router/gateway присутствуют в workspace, но политики и поведение на сбоях не читались. [Cargo.toml:6; Cargo.toml:31]
10. **Streaming — не проверено.** Adapter/router пути найдены; потоковый provider transport и вывод потребителю не прослежены. [Cargo.toml:30-32]
11. **Обработка ошибок — частично.** Playbook перечисляет типовые ошибки инструментов и восстановительные подсказки; единый формат для провайдерных ошибок не проверен. [docs/agent-tool-playbook.md:14-22; docs/agent-tool-playbook.md:96-107]
12. **Безопасность/sandbox/секреты — частично.** Документированы sandbox-границы, SSRF, Ask и DPAPI-backed секрет; enforcement и очистка секретов в логах не подтверждены кодом. [docs/agent-tool-playbook.md:62-75; docs/agent-tool-playbook.md:141-146; docs/agent-reference.md:123]
13. **Мультимодальность — не проверено.** Workspace содержит media/image-related crates/tools, но путь пользовательского мультимодального ввода через model adapter не изучен. [Cargo.toml:22; glob: crates/tool-runtime/src/tools/image_generation.rs]
14. **Субагенты/делегирование — частично.** Есть `run_agent` в документированном лексиконе и child/hive execution paths в исходниках; полная изоляция и контроль результатов не проверены. [docs/agent-tool-playbook.md:10-12; glob: crates/evohime-core/src/child_executor.rs; glob: crates/evohime-core/src/hive_delegation.rs]
15. **Тесты/документация/типизация — частично.** Справочник описывает Rust docs, IPC protocol checks, Electron typecheck и тестовые gates; покрытие конкретных агентных инвариантов не исследовано. [docs/agent-reference.md:65-77; docs/agent-reference.md:100-106]

## C. Пробелы

1. **Не подтверждён полный путь tool call → dispatch → результат → следующий запрос модели.** Мешает отсутствие чтения реализации; страдают корректность продолжения, обработка ошибок и доказуемость результата. Критичность: **high**. Проследить код execution и закрепить round-trip/ошибочные случаи тестами; точные места dispatch требуют чтения исходников. [docs/agent-tool-playbook.md:56-60; glob: crates/evohime-core/src/core_agent_execution.rs]
2. **Не проверены параллелизм и лимит итераций.** Мешает отсутствие анализа execution-кода; затронуты latency, cancellation и защита от циклов. Критичность: **high**. Документировать действующие пределы и покрыть concurrent/partial-failure сценарии; точка изменения не проверена. [glob: crates/evohime-core/src/core_agent_execution.rs]
3. **Не установлены фактические правила token budget/compression.** Мешает чтение только карты файлов; страдают длинные диалоги и сохранение инструкций пользователя. Критичность: **high**. Проследить построение контекста и fallback на переполнении в context components. [glob: crates/evohime-core/src/context_budget.rs; glob: crates/evohime-core/src/content_aware_context_compression.rs; glob: crates/evohime-core/src/core_agent_context.rs]
4. **Не подтверждены retry, timeout, rate-limit recovery и streaming провайдера.** Мешает отсутствие чтения реализации gateway/router/adapters; страдают надёжность запросов и UX долгих ответов. Критичность: **high**. Проверить policy, propagation cancellation и тесты соответствующих маршрутов; конкретный файл для изменения не установлен. [Cargo.toml:6; Cargo.toml:30-32]
5. **Не верифицировано применение permissions/sandbox и защита секретов на уровне runtime.** Мешает опора только на документационный контракт; затронуты файловые и командные инструменты, сетевой доступ и provider credentials. Критичность: **blocker** для заключения о безопасности. Проверить enforcement в permissions/tool-runtime и redaction model logs; точная точка правки не проверена. [docs/agent-tool-playbook.md:62-75; docs/agent-reference.md:114-123; Cargo.toml:3-5]
6. **Не оценено покрытие агентных инвариантов тестами.** Мешает отсутствие чтения тестовых наборов и запрет на запуск сборок/тестов в задаче; страдают regression confidence и релизная доказательность. Критичность: **medium**. Сопоставить контракты с тестами и передать исполнение CI; локально ничего не запускалось. [docs/agent-reference.md:14; docs/agent-reference.md:61-77]

## D. Топ-10 по impact/effort

Ранжирование качественное: выше поставлены сочетания высокого impact и малого/среднего effort; оценки не являются измерениями.

1. Проверить полный tool round-trip и добавить регрессионные сценарии — impact высокий, effort средний. [docs/agent-tool-playbook.md:56-60]
2. Подтвердить loop limit, cancellation и защиту от повторов — impact высокий, effort средний. [glob: crates/evohime-core/src/core_agent_execution.rs]
3. Провести code-level проверку sandbox/permission enforcement — impact высокий, effort средний. [docs/agent-tool-playbook.md:62-72; docs/agent-tool-playbook.md:141-146]
4. Проверить redaction credentials в model trace и ошибках — impact высокий, effort средний. [docs/agent-reference.md:114-123]
5. Проследить token accounting, compression и переполнение контекста — impact высокий, effort средний. [glob: crates/evohime-core/src/context_budget.rs; glob: crates/evohime-core/src/content_aware_context_compression.rs]
6. Проверить retries/backoff/rate-limit/fallback в реальном provider route — impact высокий, effort средний/высокий. [Cargo.toml:6; Cargo.toml:31]
7. Проверить streaming, cancellation и propagation в UI/CLI — impact средний/высокий, effort средний. [Cargo.toml:30-32]
8. Сопоставить полный tool registry и model-facing descriptions/schemas — impact средний, effort низкий/средний. [docs/agent-tool-playbook.md:8-12; docs/agent-tool-playbook.md:56-60]
9. Проверить контекстную изоляцию и бюджет субагентов — impact средний, effort средний. [glob: crates/evohime-core/src/child_executor.rs; glob: crates/evohime-core/src/child_execution_context.rs]
10. Связать ключевые agent invariants с CI tests и документацией — impact средний, effort низкий/средний. [docs/agent-reference.md:65-77; docs/agent-reference.md:91]

## E. Что сделано хорошо

- Канонические tool IDs, workspace-relative paths и expected_hash для правок описаны конкретными примерами. [docs/agent-tool-playbook.md:24-35; docs/agent-tool-playbook.md:159-166]
- Назначение browser_open_page/web_fetch различено; описаны SSRF-проверки, запуск команд и отдельный allow-list скриптов. [docs/agent-tool-playbook.md:69-75; docs/agent-tool-playbook.md:141-146]
- Документация предупреждает, что пустой grep зависит от literal/regex semantics, предлагает перепроверку и не позволяет считать пустой результат доказательством отсутствия кода. [docs/agent-tool-playbook.md:96-107]
- Диагностика структурирована по отдельным журналам Core, supervisor, model trace и audit; описаны размещение баз и настройки. [docs/agent-reference.md:108-121]
- Секрет provider key по документационному контракту хранится через Electron safeStorage/DPAPI и поступает Core через окружение supervisor; это подтверждение документации, не независимый runtime-аудит. [docs/agent-reference.md:123]

## F. Чего не хватает модели

- **Инструменты:** лексикон и примеры известны из playbook, но не проверено, соответствует ли model-facing tool catalogue актуальным runtime IDs и схемам. [docs/agent-tool-playbook.md:8-12; docs/agent-tool-playbook.md:56-60]
- **Формулировки системного prompt:** точный system prompt и его инструкции модели не читались; конкретные недостатки формулировок — **не проверено**. [glob: crates/evohime-core/src/core_agent_context.rs]
- **Качество описаний тулов:** playbook поясняет ограничения и различия инструментов, но синхронность этих текстов с описаниями, отправляемыми модели, не проверена. [docs/agent-tool-playbook.md:62-75; docs/agent-tool-playbook.md:96-105]
- **Формат ошибок:** известны типовые отказы и подсказки recovery; не подтверждено, получает ли модель единый машинно-структурированный формат с кодом, retryability и безопасным сообщением для всех tools/providers. [docs/agent-tool-playbook.md:14-22; docs/agent-tool-playbook.md:96-107]
- **Ограничение evidence:** обнаружение исходников по glob подтверждает только наличие путей, но не поведение их реализации; это выборочный аудит, не заключение об отсутствующих возможностях. [glob: crates/evohime-core/src/core_agent_execution.rs; glob: crates/evohime-model-router/src/lib.rs; docs/agent-reference.md:91]
