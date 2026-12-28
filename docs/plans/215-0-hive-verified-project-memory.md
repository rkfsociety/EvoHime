# План 215.0 — Проверенная память проекта: целевой recall, свежесть, независимые доказательства

Состояние: **частичный исходный кандидат Core987; CI ещё не запускался**. Аудит checkout
`7f0eba00f0030b1a16fd02b970a3e1ba768744ef` от 26.12.2026.
Цель — не увеличить объём памяти Королевы, а уменьшить стоимость повторного
изучения проекта при сохранении проверяемости и изоляции. Применяется к любому
оркестратору, исполнителю и обычному проектному чату; backend и роль не являются
источником прав. Улей — первая пользовательская поверхность для приёмки.

## Факты текущего кода

- Уже есть [Memory Governance, Memory Views / Adaptive Recall, Context Budget,
  Local Agentic RAG и Project Knowledge Notebook](../architecture/context-knowledge.md):
  единая персистентная authority `evohime-local-storage::memory_store`,
  bounded DTO `memory_domain.rs`, `MemoryWriteGate`, scope/view rights,
  provenance, expiry, pending/confirmed/superseded/forgotten, read barrier,
  workspace FTS с поколениями индекса, file/chunk hashes и final re-read.
  Notebook — каталог ссылок, не второй владелец содержимого.
- [Survey](../architecture/hive.md) уже использует `hive_project_surveys`
  в существующей Hive SQLite. `crates/evohime-hive/src/honeycomb_db.rs`
  (`ProjectSurveyBasis/Record`, `save_project_survey`) хранит
  `project_id`, workspace, fingerprint, revision и проверенную basis
  (commit, scope digest, task, worktree lease, report status).
  `pulse.rs::validate_terminal_survey` требует однозначное ordered
  runtime receipt, Core scope, точный committed basis и проверку входящих
  в карту каталогов; повторно проверяет HEAD до сохранения. Partial report
  не доказывает полный охват или смысл рёбер. Legacy/испорченная basis
  и смена корня не являются verified facts.
- `pulse.rs::compact_work_survey` ограничивает JSON карты
  `MAX_SURVEY_SUMMARY_CHARS = 12_000` (в самой функции сравнение
  `encoded.len()` — байты, ещё отдельно префикс/описание сокращения).
  При превышении лимита сначала берёт секторы и модули в порядке карты,
  потом целиком помещающиеся группы и рёбра. Учитывает ссылки и показывает
  количество пропусков, но не выбирает материалы по текущей цели:
  последний релевантный модуль/группа могут отсутствовать в prompt.
  Это статический вывод из алгоритма, не измеренная регрессия.
- `crates/evohime-core/src/task_memory.rs::workspace_scope_id`,
  `project_scope_id` нормализуют регистр и разделители путей независимо
  от ОС. Для Windows это попытка устранить алиасы; на регистрозависимой
  файловой системе разные пути могут получить один хеш. Хеш написания
  пути также не заменяет проверенную идентичность проекта/checkout.
  `task_memory_scope_id` разделяет Hive и chat; `build_lesson` специально
  использует общий workspace scope для кратких уроков восстановления
  инструментов, а не для полной памяти диалога.
- `crates/evohime-local-storage/src/memory_store.rs::upsert_lesson`
  по scoped lesson key увеличивает `confirmations` и обновляет TTL,
  не проверяя новую provenance в ветке existing record. Повторный
  вызов того же task потенциально усиливает урок, хотя
  `memory_governance.rs::validate_independent_evidence` требует различных
  источников. Это статический риск; воспроизвести его детерминированным
  тестом до изменения.
- `task_memory.rs::load_hive_project_survey_summary_from_db` — старый
  read-only путь по нормализованному workspace, без проверки verified
  basis/revision/HEAD; сокращает произвольный текст до 6000 символов.
  Исторический аудит не нашёл production caller, но в checkout `94afc5`
  найден вызов из обычного чата в `core_agent_execution.rs`. Текущий
  кандидат закрывает путь; фактическая утечка не установлена.

## Текущий узкий срез (28.12.2026)

В исходном кандидате Core987 существующий урок с непроверенной provenance возвращается без изменения confirmations, created-at, expiry и confidence; первое сохранение остаётся исходным наблюдением сбоя инструмента, не подтверждением восстановления. Обычный чат больше не получает непроверенный обзор Улья по одному пути: legacy API возвращает отсутствие данных без чтения БД, а собственный проверенный механизм Survey Улья не изменяется. Добавлены детерминированные тесты на replay до/после открытия SQLite, другой неподтверждённый task, истечение TTL и отказ от старого обзора. CI кандидата ещё не запускался. Независимый проверенный источник, durable fence после forget/eviction, trusted scope identity и проверяемый целевой recall остаются открытыми задачами плана 215.1–215.2.

Аудит текущего `94afc5` выявил production caller legacy Survey в `core_agent_execution.rs`. Историческое наблюдение ниже относится к старому checkout; доступ к хранилищу Survey не меняется.

## Продуктовый контракт

1. **Рабочий контекст** ограничен текущей целью, фрагментом workspace,
   task/run/assignment и разрешёнными MemoryView. Краткий checkpoint
   отвечает на «что известно, что сделано, какой следующий шаг»,
   не превращаясь в постоянную память всего проекта.
2. **Долговременные сведения** — уже существующие записи памяти/ноутбука/
   Survey с проверяемой ссылкой на источник, нормализованной
   идентичностью проекта, фактической revision/basis и недавностью
   наблюдения. Candidate, hypothesis, checked fact, obsolete и unknown
   различаются; ни один найденный факт не становится разрешением,
   инструкцией проекта или доказательством успешного эффекта.
3. **Избирательное извлечение**: прежде всего цель, актуальные правила,
   доказательства нужных модулей/границ/зависимостей; остальное —
   ссылки для дозированного чтения. Не передавать полную карту, историю,
   весь репозиторий или чужие tool outputs ради контекста.
4. **Изменение базы**: сохранить историю, переиспользовать только
   независимо проверенные неизменившиеся источники, пометить changed/
   removed/unknown как неактуальные до целевого re-read. При невозможности
   установления identity/basis — ограниченный read-only поиск или
   explicit unavailable; не переносить факты на другой проект и не
   превращать partial карту в разрешение менять файлы.
5. **Независимые доказательства**: один и тот же task/result или replay
   не повышает confidence/confirmations и не продлевает TTL;
   новый независимый проверенный источник может усиливать факт ровно
   один раз. Смена/отзыв подтверждённого источника обрабатывается
   существующим lifecycle, а не перезаписью истории догадкой.
6. Королева/координатор получает итоговые краткие доказательства;
   исполнитель получает только цель, критерий, необходимые источники,
   допустимые действия/пути и ограничения. Исполнитель предлагает факты,
   но не обходит Core validation, privacy, permissions, approval,
   task/worktree leases, token budget и квоты. Скрытые рассуждения,
   секреты и полные транскрипты не сохраняются/не распространяются.

## Источники и границы

Сведения о текущем продукте подтверждаются только собственным кодом,
CI и traces. Внешние материалы — идеи для контракта, не доказательство
готовности или ускорения Eva:

- [OpenAI Agents SDK: Sessions](https://openai.github.io/openai-agents-python/sessions/)
  и [Agent memory](https://openai.github.io/openai-agents-python/sandbox/memory/) —
  разделение истории сессии и долговременного извлечения/консолидации.
- [LangGraph: Memory overview](https://docs.langchain.com/oss/python/concepts/memory) —
  thread-local state и долгосрочные пространства имён.
- [Anthropic: Effective context engineering for AI agents](https://www.anthropic.com/research/effective-context-engineering-for-ai-agents) —
  ограниченный рабочий контекст, just-in-time retrieval, заметки и
  выделение контекста независимым исполнителям.
- [MemGPT, Packer et al. (2023)](https://arxiv.org/abs/2310.08560) —
  разделение ограниченного контекста и внешней памяти.
- [Generative Agents, Park et al. (2023)](https://arxiv.org/abs/2304.03442) —
  retrieval по контексту/свежести/важности и консолидация наблюдений;
  результат исследования не переносится автоматически на разработку ПО.

Non-goals: новая БД памяти, второй RAG/crawler, векторный сервис,
переписывание Core/Hive, новый scheduler/TeamSession/dispatcher,
автоматическое изменение разрешений или выбранного backend/модели,
универсальное обучение модели на проектах, публикация частных данных.
Не вводить новый tool или IPC, если существующий memory/RAG/ledger
contract может выразить нужный запрос. Не смешивать семантические
наблюдения, эпизоды задач и правила с разной authority в одной
непроверенной текстовой сводке.

## Зависимости и границы реализации

Blocking: действующие канонические contracts Core-owned memory
(governance 50, views 96, RAG/namespace 131, notebook 143), privacy/
permissions/approval, worktree isolation 61 и Survey acceptance,
release gate текущего checkout. Для этапа 215.2 — подтверждённый
действующий dispatch/lifecycle выбранного backend без обхода известных
регрессий. Не ждать завершения всего более раннего 193/209, если
необходимый конкретный контракт уже существует и проверен; их
неисправленный необходимый gate блокирует только соответствующий срез.

Optional: [193](193-0-core-agent-coordination-loop-guards-and-session-recall.md)
(session query/loop guards) для расширенного read coverage и session recall;
[209](209-0-core-codex-cli-hive-agent-sessions.md) для adapter session lifecycle,
не заменять его проектной памятью; 208 для общей модели расходов,
213 для унификации UI. 215 владеет только scoped verified project facts,
выбором/свежестью и независимостью evidence, а не состоянием backend.

## Этапы, recovery, rollback и evidence

- [215.1](215-1-hive-verified-project-memory.md) — контракт Core, identity,
  provenance, dedup и безопасная миграция.
- [215.2](215-2-hive-verified-project-memory.md) — целевой runtime recall,
  частичное обновление, передача контекста и restart.
- [215.3](215-3-hive-verified-project-memory.md) — typed projections и
  понятные причины/актуальность, без нового UI-хранилища.
- [215.4](215-4-hive-verified-project-memory.md) — тесты, живой сравнительный
  прогон, измерение, выпуск и перенос принятых контрактов.

Каждый этап можно принять отдельно только по собственным тестам и
readiness gates. Незавершённый или старый результат остаётся старым,
не считается новым успешным сохранением. Откат отключает новый выбор
контекста/интеграцию для новых задач, не отменяет выполненный внешний
эффект, не стирает журналы/подтверждения и не открывает устаревшие
scope/secret записи. Нельзя возвращать небезопасный alias/replay как
«совместимый fallback». Чтение кода, итоговый diff и
`git diff --check` локально допустимы; сборки и тесты только CI согласно
[AGENTS.md](../../AGENTS.md). Сохранять точные SHA, версии затронутых
модулей, обезличенные счётчики и результат CI/живой проверки; план сам
по себе не является release evidence.

## Критерии принятия overview

- [ ] Подтверждены фактические owners/границы и старые контракты,
  новый storage owner не создаётся.
- [ ] Согласованы невмешательство в разрешения, разделение scopes/revisions,
  механизм доказательств, обязательные блокирующие проверки и откат.
- [ ] Следующие этапы имеют отдельные CI и живые критерии; число
  сохранённых заметок само по себе не считается эффективностью.
