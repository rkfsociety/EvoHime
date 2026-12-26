# EvoHime — доменный контракт: Hive, роли и координация агентов

Канонический контракт домена улья (Hive), делегирования, ролей и координации команд. Обновлено: 2026-12-12.
Остов архитектуры: [../architecture.md](../architecture.md).

### Доступность проектов

Сохранённый проект остаётся зарегистрированным, если его папка временно
недоступна или перемещена. Это не мешает добавлять и удалять другие проекты.
При регистрации новой папки и изменении пути проверяется её существование.
Изменение пути сохраняет идентификатор и разрешения проекта.

### Разрешения проектов

`HiveSettings.project_permissions` хранит пользовательские разрешения отдельно
для каждого зарегистрированного проекта: чтение, правка файлов, команды и
тесты, коммиты, push и политику публикации Git. Core применяет их к каждой Hive-сессии; при создании
временного worktree исходный путь проекта передаётся через IPC отдельно, чтобы
политика сохранялась в worktree и у делегированных агентов. Разрешённые
настройкой действия не требуют повторного подтверждения пользователя.

`git_push_policy` задаётся отдельно для каждого проекта и по умолчанию равен
`manual`. Режимы `after_each_commit` и `after_goal_completion` требуют разрешения
на коммиты и push. Core требует успешную проверку до коммита и блокирует другие
изменения, пока положенный по политике push не завершится. Для автоматической
публикации Core берёт remote и целевую ветку из upstream основной ветки проекта
и выдаёт Королеве ограниченный прямой `git_push` без force. Если модель вызывает
другое действие, Core возвращает её к обязательному push и продолжает задачу.
Если upstream не настроен или remote
отклоняет push, Hive сообщает о блокере и сохраняет worktree.
При отказе `non-fast-forward` или `fetch first` Королева может вызвать
`git_fetch`, затем `git_merge` для настроенной upstream-ветки. Core выбирает
целевую ветку из настроек проекта. Восстановление разрешено в изолированном
Hive worktree при допусках на правки, коммит и push. После merge Core сбрасывает
подтверждения проверок и требует повторной проверки перед обычным push.
При конфликте, ошибке fetch, повторном отказе или исчерпании лимита шагов
задача останавливается с сохранением локальной работы. История не переписывается.
Если восстановление недоступно, Core сообщает `git_push_history_diverged`.
Для автономного Pulse без сохранённой формальной цели успешная итоговая проверка
Королевы считается завершением задачи для `after_goal_completion`; если цель
сохранена отдельно, требуется её явная проверка через `goal_verify`.
Если срок push наступил на пределе шагов задачи, Core резервирует ограниченный
ход для публикации и финального ответа.
Успешная публикация сама по себе не принуждает Королеву к финальному ответу.
Если проверка ещё не подтверждена, Core направляет её на оставшуюся проверку
без повторного commit/push и без нового бюджета. Отсутствие результата CI
не считается успешным CI.
Подтверждённое новое действие дочерней роли или новое доказательство
учитывается как прогресс родительского цикла, а следующая правка сбрасывает
предыдущее подтверждение коммита. Простое повторение отчёта не является прогрессом.
Выбранный режим и наступление срока публикации фиксируются в `model-trace.jsonl`
событиями `task.git_push_policy` и `task.git_push_policy_due`.

Настройка Улья имеет приоритет над конфликтующими инструкциями репозитория
для коммитов и публикации этих изменений: `manual` запрещает
автоматический push, остальные режимы требуют публикацию в заданный момент.
Остальные правила проекта, включая проверки и требования к содержимому,
продолжают действовать.

### Сводка работы по проектам

Постоянно видимая панель сводки находится над картой Улья. Она использует тот
же выбранный проект, что и карта, и показывает скользящие периоды 24 часа,
7 дней и 30 дней. Источник данных — долговечный журнал Core: при старте Hive
задачи записывается `hive.task.scope` с `project_id`; события `child.workflow`
связывают проект с делегированными задачами. События `task.*`, `tool.started` и
`tool.telemetry` дают числа задач, успешных записей файлов, уникальных путей,
делегирований и запусков команд. Electron получает агрегаты и не более
20 последних обезличенных записей каждого вида неудач за выбранный период:
дата, состояние, известная роль, безопасная категория и этап ошибки, код HTTP
при наличии. Тексты ошибок, пути, имена задач и идентификаторы не передаются.
Счётчики ошибок задач и неудачных дочерних назначений могут пересекаться;
отдельный недавний снимок Улья не привязан к периоду. Завершения разделены
по реальным terminal_status, включая частичный результат и исчерпание бюджета;
остановки показаны отдельно. Историческая неизвестная причина обозначается
как не записанная, а не реконструируется. Новые терминальные ошибки с типизированным
ответом провайдера сохраняют канонический код и подтверждённый HTTP-статус,
без сырого ответа провайдера. Состояние Codex, требующее сверки результата,
отличается от общей ошибки ядра; неизвестный исход не возобновляется автоматически.
Новые записи дочерних назначений содержат только безопасную проекцию причины.
Число уникальных путей отражает цели
вызовов записи; число успешных записей берётся из `tool.telemetry.ok`. Старые
задачи без записанного project scope могут быть распределены неполно. Проекция
ограничена 50 001 событием за 30 суток и сообщает об усечении, если достигнут
предел.

Секция «Модели и токены» использует фактические данные двух долговечных
источников: append-only `context_ledger_usage` (входные/выходные токены,
кешированные входные токены, период по `recorded_at`, только маршруты `hive`
и `hive_fallback`) и уникальные маркеры отправки `model_requests` (число
записанных Core-вызовов по `dispatch_at`, не число скрытых HTTP-повторов).
Связь с `model_responses` используется только для средней задержки успешных
ответов. Кеш является частью входных токенов, не прибавляется к общему числу;
счётчики выборок показывают полноту измерений. Codex учитывается отдельным
счётчиком подтверждённых логических ходов по `hive.codex.turn_acknowledged`:
один ход на точное назначение и fenced revision, только после подтверждения.
История Codex до появления нового события, токены и время ходов Codex не
оцениваются по догадкам. Неизвестные значения отображаются «—». Выборки
ограничены 50 001 строкой каждая, усечение и доступность источников
отмечаются отдельно. Сопоставление выполняется по сохранённой привязке
проекта и задания; неоднозначные и отсутствующие привязки исключаются.
Сырые данные запросов, ответов, идентификаторы внешних сессий и ключи в
агрегат не попадают. Ошибка записи метрики Codex не повторяет выполненный ход.

EN: Project summary reports recorded API input/output/cache tokens and Core
request dispatches, mean successful response time, and separately acknowledged
Codex logical turns. Missing or truncated data is identified, cached tokens are
part of input, and external turn re-execution never depends on metrics storage.

## Self-Development Loop

Саморазвитие включается допусками конкретного проекта: флаг `allow_self_tools`
в разрешениях проекта. Инструменты Self-Tools работают от корня checkout
этого проекта и никогда не изменяют файлы установленного или запущенного
бинарника EvoHime; без включённого допуска Self-Tools не попадают в доступный
модели каталог. У Улья нет отдельного «особого» проекта-исходников: любой
зарегистрированный проект с включённым допуском получает одинаковые
возможности.

Реестр публикует `eva_workspace_read_file`, `eva_workspace_write_file`,
`eva_workspace_run_command`, `eva_workspace_git_status`, `eva_workspace_git_diff`,
`eva_workspace_git_commit` и `eva_workspace_git_push` под capability
`eva_self_development`. Core перед выдачей и исполнением проверяет доверенные
role/depth: доступны только top-level Queen/coordinator, worker и sub-agent
получают `PermissionDenied`. Файловые пути разрешаются относительно checkout;
абсолютные пути, traversal, symlink escape и shell composition отклоняются.
Команды проходят узкий allow-list и ограничены пятью минутами, результат
содержит stdout, stderr и exit code.

Self-Development Loop: прочитать исходник → записать ограниченное изменение →
запустить тестовую команду → commit только изменённых Self-Tools файлов → push.
Любая следующая запись сбрасывает тестовый допуск; push отклоняется без
успешной тестовой команды в текущей сессии либо при любом незакоммиченном
состоянии checkout. Commit не использует `git add -A`, поэтому не включает
изменения сторонних процессов. Текущая работающая система остаётся неизменной
до отдельной поставки/установки нового пакета.

## Автономность Королевы и снимок состояния Улья (IPC)

Настройка `proactive_evolution_enabled` (переключатель «Автономность Королевы»)
имеет семантику безопасного старта: Hive-демон при каждом своём запуске
сбрасывает её в `false`, чтобы улей не продолжал автономную работу сам по себе
после перезапуска процессов. Оболочка восполняет это только внутри текущей
сессии Евы: она запоминает выбор пользователя (команда `core.setHiveSetting` с
ключом `proactive_evolution_enabled`) и после каждого (пере)подключения к Core
в течение текущего запуска Евы возвращает `true`, через несколько секунд после
подключения — чтобы сброс демона успел выполниться раньше. Сессионная память
живёт только в процессе оболочки: повторный запуск Евы всегда начинается с
выключенной автономностью.

Разрешения проекта `allow_self_tools` и `allow_autonomous_pulse` не включают эту
глобальную настройку: для автономной работы должны быть разрешены оба уровня.

Команда `HiveState` обслуживается по-разному по клиенту: соединение,
прошедшее handshake с capability `hive-daemon` (только Hive-демон), получает
снимок, построенный Core напрямую из журнала; прочим клиентам снапшот
транслируется из живого демона, а при его недоступности — из журнала. Демонам
прямой ответ обязателен: трансляция запроса состояния обратно в демон
зациклила бы его единственную сериализованную Core-сессию.

## Специализированные child workflows

Child workflow является Core-owned orchestration boundary. `TypedChildTaskRequest`
и `TypedChildReport` имеют версию контракта, correlation ID и parent sequence;
Core повторно проверяет JSON Schema, размер, provenance и grant subset при
создании, каждом tool-call и при fan-in. Роли ограничивают capability loadout:
implementer может писать только в выданной области, tester — выполнять тесты,
reviewer получает summary-only и не имеет права записи. Отказ сохраняется в
audit без исходного payload.

Состояния проходят только через `Created → Queued → Running → Validating →
WaitingParentAcceptance → terminal`; lease хранит wall-clock и monotonic
deadline, boot id и holder process id. Transport retry ограничен тремя
попытками, revision — тремя, а dead-letter хранится 30 дней. SQLite migration
24 добавляет `coordinator_child_checkpoint` и атомарный per-parent sequence;
терминальные lease очищаются идемпотентным sweep. После перезапуска checkpoint
повторно проверяется по lease/boot и provenance, а fan-in детерминированно
отмечает superseded evidence и unknown conflicts.

Контекст child передаётся только по выбранному allowlist. Большой report можно
вынести в Core-owned `ArtifactStore` только с явным флагом; Sensitive/Secret
offload запрещён. Чтение artifact каждый раз проверяет текущую parent chain,
scope grant и выбранный context, поэтому renderer не получает raw transcript.
`OperationsPanel` отображает typed projection timeline (role, state, revision,
budget, lease, reason, dead-letter), глубину child-задачи (`depth=1` для
рабочего, `depth=2` для подагентов) и состояние ленивого fan-out
(`подагенты N / M`, число ожиданий отчёта, «в работе», «ожидает решения»,
«расширение grant'а запрошено»), отделяя trace projection от audit.

Глубина child nesting ограничена явной константой `MAX_CHILD_DEPTH = 2`:
королева делегирует рабочему (`depth = 1`), а рабочий может порождать
подагентов (`depth = 2`). Подагент уровня 2 не может порождать детей:
`ChildDepthExceeded` возвращается раньше любой capability-проверки. Глубина 3
и больше запрещена. `NestedChildForbidden` не снят глобально: он остаётся для
вложенного запроса без действующего runtime-контекста и для legacy-пути,
который не несёт delegation grant.

Один дополнительный hop разрешается только явным delegation grant, выданным
королевой в исходном `TypedChildTaskRequest` (`DelegationGrant`: роль,
purpose, grants, бюджет, acceptance criteria и `max_children`).
`max_children` — потолок, а не план: королева выбирает его по форме задачи
(явное решение или детерминированная эвристика
`HiveSettings::choose_delegation_ceiling` от длины цели, числа context items и
независимых областей), а рабочий порождает подагентов по требованию —
запускает одного, ждёт accepted report, оценивает прогресс по
`DelegationProgressPolicy` и либо завершается раньше потолка с
неиспользованным бюджетом, либо запускает следующего. Одновременно в работе не
больше `max_parallel_subagents`; значение 0 разрешает Королеве использовать
весь запросом выбранный набор, ограниченный RPM активного провайдера. Поэтому
несколько детей идут в этих границах.

Core может выполнить одним пакетом несколько независимых read-only делегирований
или несколько встроенных `implementer` только если у каждого явно задан свой
непересекающийся workspace-relative `scope`. При любой ошибке разбора, пустом,
абсолютном или traversal scope, пересечении областей либо смешении ролей пакет
выполняется последовательно. Для scoped implementer Core определяет границу
файла или существующего каталога на весь запуск. Не добавляет фиктивный
префикс `workspace/` к путям, передаваемым в policy preflight и файловые
инструменты. Scope ограничивает запись, а не чтение: `read`, `read_many`,
`file_stat`, `list_dir`, `glob` и `grep` могут читать зависимости всего
workspace в пределах исходных разрешений. `path=.` означает корень проекта.
Сначала проверяется точный путь проекта, затем допустимый короткий путь
внутри scope. Запись за его пределами запрещена. Несуществующий scope означает
создание ровно одного файла, а не неограниченного каталога. Ошибочные пути не
восстанавливаются по глобальному совпадению суффикса; symlink/junction в пути запрещены.
Shell и Git отключены. Роль-сессии разделены по нормализованному scope.
Эти проверки не заменяют обычные permission gates и workspace sandbox.
При изменении RAG-источника перед выдачей ответа Core не выдаёт старую цитату
за актуальную: при наличии шага повторно формирует отчёт без устаревшего блока;
иначе сохраняет ограниченные фактические результаты инструментов и помечает
неполный итог. Отрицательная или недоступная итоговая проверка, незакрытые
требования и деградировавший отчёт не дают обычного успешного terminal status.
EvaPulse различает partial/budget_exhausted и полное завершение.

Рабочий не может расширить grant или синтезировать новый: executor берёт
только исходный grant, проверяет `grants ⊆ grants рабочего` на каждом spawn,
выделяет подагенту детерминированную долю остатка
(`remaining / max(1, slots_left)` с нижней границей 1), возвращает
неиспользованное время после отчёта и очищает delegation у подагента. Без
grant попытка вложенного запуска отклоняется типизированной ошибкой
`delegation_not_granted`. Когда потолок исчерпан, а подзадачи остались, рабочий
формирует `DelegationExtensionRequest`; увеличить потолок может только
queen-side `lazy_delegation::extend_delegation` и только в пределах
`HiveSettings`. Отказ королевы (`DelegationAuthority`, по умолчанию
`DenyDelegationExtensions`) завершает fan-out частичным результатом, а
`LazyDelegationState::extend_ceiling` всегда возвращает
`DelegationExtensionNotAllowed`. `BoundedTaskGroup` продолжает ограничивать
общий пул. Fan-in двухуровневый: рабочий принимает accepted
`TypedChildReport` каждого подагента, объединяет bounded findings/sources с
собственным отчётом и возвращает агрегированный отчёт королеве через тот же
`child_workflow` writer.

`HiveSettings` (`hive_settings.rs`, scope `hive` в отдельном `settings.db`,
таблица `schema_agent_configurations`) — жёсткий страховочный потолок, а не план
порождения: per-worker 16, parallel 4, workflow-wide 64. Превышение
отклоняется (`DelegationCeilingAboveHiveLimit`,
`DelegationWorkflowGuardExceeded`), но дефолт никогда не означает «породи
столько». `0` для per-worker и parallel означает «без отдельного потолка»
(действует workflow guard), а `max_total_subagents_per_workflow = 0`
недопустим. Ceiling и счётчики принадлежат состоянию рабочего, а не UI:
`ChildProjection` несёт `spawned_subagents`, `planned_ceiling`,
`extensions_granted`, `lazy_waiting`, `in_flight_subagents` и
`extension_requested`; старые projection без этих полей воспроизводятся с
нулями.

Визуализация улья — отдельная read-only проекция: `hive_state::HiveStateSnapshot`
(`crates/evohime-hive/src/state.rs`) агрегирует последние `child.workflow`
записи журнала (окно не больше 512 событий), настройки `HiveSettings` и роли
активных записей `persistent_agent_registry`. В окно попадают только поддеревья,
корень которых привязан к `hive-system-chat` или принят через typed boundary
EvaPulse:
одинаковые шаблоны, запущенные обычным чатом, не становятся «агентами улья».
Snapshot содержит статус королевы,
счётчики (`total_agents_online`, `active_tasks`, `efficiency_percent`), департаменты
по ролям, активных агентов с глубиной и прогрессом подагентов, `task_flow` и
текущие лимиты, настроенный `daily_budget_usd`, число начатых задач за UTC-сутки
и среднюю длительность
завершённых задач, а также дневную оценку стоимости DeepSeek. Task metrics
вычисляются SQL-агрегацией по durable `events`-журналу; при ошибке чтения
показываются нули. Это производная проекция, а не второй источник правды: она не
запускает и не останавливает агентов, не содержит prompt, отчётов или вывода
инструментов, а пустой журнал или реестр дают пустые массивы и нули вместо
ошибки. Electron запрашивает её командой `core.getHiveState` (proto command 286,
ответ — событие `hive_state.snapshot`) раз в 2 секунды и показывает её на
отдельной вкладке «Улей». При ошибке чтения настроек Core отвечает событием
`hive_state.unavailable`. До следующего успешного чтения сохраняется предыдущий
снимок, включая список проектов и лимиты агентов. Lifecycle и `next_wake_at_ms` EvaPulse не являются
частью Hive snapshot: оболочка получает их отдельной командой
`core.getEvaPulseStatus` как `eva_pulse.status`. Budget-секция агрегирует за
скользящие минуту/час/сутки только committed dispatch-маркеры выбранной модели
и RPM/RPH/RPD из активной route configuration; нулевой cap означает
«без настроенного лимита». Дневная квота токенов считается по фактическому
usage, записанному с scope маршрута (`hive` или `hive_fallback`), поэтому
расход основного и резервного маршрутов и общих чатов не смешивается; окно
квоты — календарные сутки UTC либо скользящие 24 часа, по настройке. Когда
квота исчерпана, EvaPulse не отправляет новые задачи этого маршрута. Провайдер
в проекции — это выбранный профиль
(`deepseek`, `literouter`, `openrouter`, …); счётчики запросов запрашиваются по
транспорту и точной модели, потому что именно транспорт записывает immutable
provenance ledger. Для DeepSeek Core сохраняет
prompt/completion и provider-reported cache-hit tokens в append-only
`context_ledger_usage`; snapshot суммирует текущие UTC-сутки по модели
`deepseek-flash` или `deepseek-v4-pro` (retired-написания `deepseek-v4-flash` и
`deepseek-v4-flash-vision-exp` считаются по тарифу Flash), учитывая
peak/off-peak по времени отправки каждого запроса и публичный тариф. Строки
выбираются по провайдеру и точной модели из immutable ledger, поэтому смена
маршрута не смешивает расходы. Это оценка
по фактическому usage, а не billing statement; отсутствующий cache-hit считается
cache miss, unknown model или недоступная история не отображаются как нулевой
расход. Peak hours: 01:00–04:00 и 06:00–10:00 UTC в будни, кроме официальных
праздников Китая (текущий проверенный календарь 2026, [официальное уведомление](https://www.gov.cn/zhengce/zhengceku/202511/content_7047091.htm)); для других лет стоимость намеренно недоступна, пока календарь не обновлён. Тариф берётся из
[документации DeepSeek](https://api-docs.deepseek.com/quick_start/pricing/).
Статус и точный `wake_at_ms` появляются только когда
достигнут настроенный cap и известен старейший dispatch в окне. Ошибка провайдера
сама по себе не объявляется паузой или cooldown: gateway может повторить запрос
или выбрать другой разрешённый маршрут. Approval banner и чат используют один
renderer-state решённых ID, но решение всегда отправляется только через
`core.resolveApproval`, а Core остаётся источником полномочий. Число активных
запросов отображается на пункте «Улей» в навигации. Если чтение dispatch-history
не удалось, snapshot явно отдаёт `budget.history_available = false`: UI показывает
прочерк вместо фиктивных нулевых счётчиков и не объявляет cap исчерпанным.

Настройка пути передаётся командой `core.setEvaWorkspacePath` (proto command
288). Core принимает только существующий корень отдельного Git checkout,
который проходит `EvaWorkspace::open` и не совпадает с каталогом установленного
или запущенного продукта. Некорректное или пустое значение очищает настройку и
возвращает отказ с диагностикой; UI показывает ошибку и не считает инструменты
включёнными.

### Фоновый цикл EvaPulse

`HiveObservationDaemon` — единственный фоновый цикл улья, запускаемый отдельным
процессом `evohime-hive-daemon`. Level 1 наблюдения работает по
`HiveSettings.local_observation_interval_secs` (по умолчанию 60 с) и не вызывает
модель; Level 2 принятия решений ограничен
`HiveSettings.llm_dispatch_interval_secs` (по умолчанию 1800 с), бюджет — из
`HiveSettings.daily_budget_usd`. Перед каждым пробуждением демон читает те же
committed-наблюдения, что и snapshot: dispatch-окна, дневную оценку DeepSeek и
bounded-окно `child.workflow`. Порядок решений фиксирован: явное окно 429 →
дневной бюджет → исчерпанный provider cap → новые упавшие воркеры → изучение
изменившегося проекта или обычная автономная работа → `all good`.
В состоянии `all good` демон пишет `EvaPulse: all good` в `core.jsonl` и
`tracing`; при падении воркера формируется один bounded `EvaPulseSignal`
(не больше восьми id), и только `HiveSignalReceiver` создаёт по нему задачу
Улья через `TaskCoordinator`. Для проекта с включённым допуском
`allow_self_tools` prompt recovery-задачи направляет Королеву в checkout и
`eva_workspace_*`; Core предлагает инструменты только этой задаче после
проверки допусков проекта. Capability `eva_self_development` ограничена
queen/coordinator на глубине 0. Разрешения каждого инструмента проходят обычный preflight/approval,
workspace tools запрещают изменение файлов вне изолированного checkout, а их
тестовый gate не допускает commit/push до успешного теста и чистого репозитория.
DeepSeek автоматически не выбирается: фоновый маршрут остаётся primary
LiteRouter, платный fallback не включается. Без workspace создаётся обычная
read-only investigation-задача.

Перед первой автономной работой демон запускает read-only `Survey`: Королева
параллельно поручает двум исследователям структуру проекта и историю с правилами.
Если в первом ответе модели пришло одно поручение исследователю и доступны
два места, Core разделяет его на эти две части и возвращает общий ответ.
Архитектор получает результаты исследования перед проектированием карты.
Королева утверждает blueprint архитектора. В схеме 2 архитектор сам
выбирает модули, визуальные районы и их оттенки, связи, а также рабочие группы с
ролями, целями, обслуживаемыми путями и вместимостью. Bounded-сканер проверяет
реальные каталоги и собирает статистику; путь `.` обозначает корень checkout,
поэтому исходники в корне группируются под ним. Файлы не являются путями модулей.
Renderer группирует модули по выбранным
районам без фиксированного каталога типов или ролей. Survey сохраняется только
после проверки полного состава города. Если blueprint отсутствует или
некорректен, город остаётся пустым и автономная работа не стартует. Отчёт
сохраняется в `hive_project_surveys` (`hive.db`, schema v5) вместе с отпечатком
проекта (HEAD для Git, сигнатура структуры для остальных папок). Pulse выбирает
отчёт по `project_id`. [Правила повторных попыток](../hive-architecture.md)
ограничивают обследования одной версии проекта. Пока отпечаток не изменился, перезапуск
демона переиспользует отчёт и не тратит токены на повторное изучение; при
изменении проекта выполняется инкрементальное обновление с предыдущим отчётом.
Обычная автономная задача использует `role_id`, `objective` и `module_paths`
групп из blueprint и регистрирует выбранную роль через `hive_register_role`, если
она ещё недоступна; затем сама решает, реализовать существующий план, найти
улучшение или подготовить отчёт, если улучшать нечего.

До создания task worktree Hive проверяет полный Git-срез исходного checkout:
чистое дерево, существующий upstream, fetch и равенство истории с remote; если
локальная ветка отстаёт — допускается только fast-forward. Dirty tree,
неопубликованные локальные commits, diverged history, незавершённая Git-операция
или недоступный remote блокируют старт задачи. Перед каждым commit/push роль
`researcher` должна перечитать все применимые `AGENTS.md` и проектные правила.
Публикация после commit разрешается только в рамках правил проекта, после
обязательных проверок и при отсутствии активных Actions; требования PR и
подтверждения пользователя не обходятся.

Бюджет защищён на уровне демона, а не UI: `daily_budget_usd = 0` блокирует
создание задач, достигнутая оценка расхода останавливает цикл до ближайших UTC-суток,
исчерпанное окно провайдера Улья — до точного `wake_at_ms`. Если бюджет или usage
недоступны, демон не выдумывает ноль и не включает платный маршрут. Фоновые
задачи EvaPulse и системный чат Улья (`hive-system-chat`) строго изолированы на
собственном маршруте `"hive"` (создаётся из отдельного `HIVE_API_KEY` либо при
явном выборе локального `ollama`) и опциональном резервном маршруте Улья
`"hive_fallback"` (`HIVE_FALLBACK_API_KEY`, `hive_fallback_provider_profile`,
`hive_fallback_model`): если Улей не настроен, он не использует глобальных
провайдеров чата и их API-ключи, `ModelGateway` разрешает fallback только
внутри изолированного пула Улья (`"hive"` → `"hive_fallback"`, запрещая переход
на глобальные маршруты и выбор `"hive"`/`"hive_fallback"` обычными чатовыми
задачами), а статус EvaPulse без настроенного `"hive"` остаётся `sleeping`
(`primary_route_unavailable`). Выбор основной и резервной модели в настройках
Улья выполняется из списка моделей выбранного провайдера Улья через каталог
Core (`core.listModelCatalog` в режимах `hive_catalog` / `hive_fallback_catalog`;
для `literouter` поддерживается выбор режима бесплатных (`:free`) или платных моделей).
Лимиты RPM/RPH/RP4H/RPD, дневная квота токенов и время её сброса сохраняются
независимо для каждой пары «провайдер + модель», отдельно для основного и
резервного маршрутов. Если для модели ещё нет своих значений, используются
провайдерские значения по умолчанию; старые настройки мигрируют как лимиты
ранее выбранной модели, не меняя лимиты других провайдеров.
Core остаётся единственным владельцем действующих ключей и маршрутов Улья.
По IPC демон получает актуальный снимок только двух изолированных маршрутов
(`hive`, `hive_fallback`) с замещёнными ключами, URL и account metadata.
Снимок обновляется на каждом цикле наблюдения и перед фоновой отправкой,
поэтому сохранение ключа, модели или лимита не требует перезапуска демона.
Если Core не предоставил свежий снимок, IPC-адаптер возвращает пустой маршрут
(fail-closed), не выбирая глобальный ключ или устаревший маршрут.
Gateway публикует агрегированный сигнал модели в `rate_limit_signal`;
он может отражать cooldown или квоту, но сам по себе не подтверждает HTTP 429.
Типизированное `rate_limit_details` отделяет квоту с известным сбросом от квоты
без подтверждённого времени восстановления; в последнем случае срок ожидания
является только временем повторной проверки. Для старого Core остаётся общий
статус. Демон не меняет порядок допуска и спит согласно существующему окну.
`HiveObservationSnapshot.reason` различает настроенные окна RPM/RPH/RP4H/RPD,
настроенную квоту токенов, наблюдение аккаунта провайдера и дневной бюджет.
Поле совместимо со старыми версиями; без причины показывается общий статус.
См. [диагностику ожидания](../audit-windows-hive-long-run-2026-12-24.md).

Маршрут `"hive"` на IPC-границе нельзя выбрать одним клиентским
`preferred_route_hint`: Core назначает его только IPC-клиенту с подтверждённой
handshake-ролью `shell` (оболочка Electron) и
`conversation_id = "hive-system-chat"`; одноимённый запрос CLI/listener и
значение `"hive"` из обычного чата сбрасываются. Фоновые задачи EvaPulse
создаются Core внутри доверенного координатора. Renderer Улья читает prompt,
сообщения Королевы, разрешения и терминальные состояния из typed event log
конкретно `hive-system-chat`, а не из общего redacted task stream; общая лента
используется только для Hive/EvaPulse снимков и беззадачных системных событий.
Live-подписка на typed log принадлежит конкретному аутентифицированному
соединению: другое подключение (CLI, listener, второй клиент) не может
перехватить или перенастроить поток Улья. Отказ приёма сообщения (`accept`)
гасит ожидание и показывается ошибкой, а не оставляет индикатор включённым. Это
не позволяет активности обычного чата зажечь индикатор Королевы или появиться в
мини-чате Улья.

`core.togglePulse` остаётся authenticated compatibility/diagnostic command, но
не является режимом Улья: панель не управляет расписанием EvaPulse и не связывает
его lifecycle с typing, approvals или жизненным циклом Королевы. Renderer только
отображает отдельную `eva_pulse.status` projection и не вычисляет бюджет,
recovery или окно сам.

## Граница владения EvaPulse и Улья

Улей и фоновое наблюдение — независимые подсистемы: Core владеет выполнением
задач, лимитами, approvals и маршрутизацией, а `evohime-hive-daemon` — расписанием,
статусом, отменой и проекциями наблюдения. У них отдельные состояние, recovery и
health status. `HiveObservationDaemon` владеет
только собственным расписанием, статусом, отменой и outbox; у него нет
публичного доступа к `TaskCoordinator`, Hive snapshot и внутренним
task/approval registries — координатор скрыт внутри `HiveSignalReceiver`, куда
демон передаёт только валидированный сигнал. `HiveSettings` читается только
read-only, как источник собственного интервала, бюджета, квоты и разрешённого
маршрута. Улей не управляет
включением, расписанием или recovery EvaPulse. Связь идёт через
`eva_pulse_boundary` (`crates/evohime-hive/src/pulse_boundary.rs`).

`EvaPulseSignal` — версионированный (`CONTRACT_VERSION = 1`) metadata-only
envelope: `message_id`, `correlation_id`, `source`, `idempotency_key`, `kind`
(`observation`, `recovery_review`, `evolution_review`), `created_at_ms`,
`expires_at_ms` и `payload`. Prompt, raw model output и секреты в envelope не
передаются. Границы: payload ≤ 16 KiB, identity-поля ≤ 128 ASCII-байт, TTL
> 0 и ≤ 24 часов, `created_at_ms` не в будущем относительно момента приёма.
Проверка срока действия выполняется при приёме сигнала, а не по времени
создания, поэтому отложенная доставка не проходит как валидная.

`HiveSignalReceiver` — единственный владелец перехода `accepted → Hive task`.
Он валидирует сигнал, проверяет `HiveSignalResult` и создаёт обычную задачу
через `TaskCoordinator::dispatch`, то есть тот же путь, что и любая задача
Улья. Контракт исхода содержит `accepted`, `rejected`, `deferred` и `failed` с
redacted `reason`; текущая реализация принимает валидный сигнал, а любой отказ
валидации или dispatch превращается в dead-letter с детерминированным reason,
так что `rejected`/`deferred` остаются зарезервированными типизированными
исходами решения Королевы, а не молчаливым успехом.
EvaPulse передаёт лишь валидированный сигнал, prompt и уже разрешённый
`preferred_route_hint`; маршрут `"hive"`/`"hive_fallback"` остаётся
Core-owned и на IPC-границе недоступен клиенту.

`HiveTaskOrigin` (`hive_internal`, `eva_pulse`) — только provenance, а не
capability и не расширение полномочий. `validate_result` отклоняет результат,
в котором `accepted` пришёл без `origin = eva_pulse` либо не-`accepted`
пришёл с task origin, поэтому подделанное происхождение не даёт задаче
approval или grant. Approval принятой задачи возникает из её собственного
выполнения и разрешается только через `core.resolveApproval`, поэтому он
виден в панели Улья наравне с задачами `hive_internal`.

Durability и recovery: принятие записывается redacted
`eva_pulse.signal.accepted`, отказ — `eva_pulse.signal.dead_letter` с
детерминированным reason code (raw payload и текст ошибки не сохраняются).
Retention ограничен 512 последними записями каждого из этих двух kind;
остальные события журнала не затрагиваются. Живой dedup держит bounded fence
из 512 `idempotency_key`, а при подключённом `EventJournal` приём
восстанавливает последние acceptance-записи после перезапуска и возвращает уже
созданный `task_id` вместо второй задачи; при ошибке dispatch reservation
освобождается, чтобы повтор оставался возможным. Перезапуск EvaPulse
восстанавливает только свой outbox/status и не переигрывает задачи Улья;
перезапуск Улья восстанавливает задачи и approvals из журнала и не запускает
цикл EvaPulse.

Lifecycle публикуется раздельно: Hive snapshot (`HIVE_STATE_SCHEMA_VERSION = 7`)
больше не сериализует Pulse-поля и читает старые schema 1–6 через
совместимый fallback, а статус EvaPulse отдаётся отдельной версионированной
проекцией `EvaPulseSnapshot` (`owner = eva_pulse`) командой
`core.getEvaPulseStatus` (proto command 292) как событие `eva_pulse.status`.
Пустая projection (без daemon в этом процессе) возвращает `unavailable` с
`enabled = false`, а не выдуманный `sleeping`. Ручное управление Pulse остаётся
`core.togglePulse` (proto command 287) и не считается режимом Улья.

Поле `parent_is_child` само по себе — утверждение вызывающей стороны, а не
доказательство. Доверие к нему проверяется по runtime-маркеру
`child_execution_context::ChildExecutionContext`: `RegisteredChildExecutor`
устанавливает task-local контекст только вокруг выполнения воркера, вычисляя
`depth = parent.depth + 1` (верхний уровень — 1), а `validate` читает его.
Маркер не сериализуется, не входит в IPC-контракт, не наследуется другим task
и несёт глубину вместе с признаком разрешённой делегации, поэтому command
handler и IPC никогда не могут подделать `depth`. Если `parent_is_child = true`,
а маркера нет, запрос отклоняется типизированной ошибкой
`child_context_missing`; если маркер есть, но глубина превышает
`MAX_CHILD_DEPTH`, возвращается `child_depth_exceeded`. Запрос без маркера и без
child-признака остаётся обычным верхнеуровневым вызовом.

Lifecycle и accepted-report запись имеют один writer:
`child_workflow::persist_child_checkpoint` и
`child_workflow::record_accepted_child_report`. Executor и legacy-команды
`SubmitChildRequest`/`SubmitChildReport` используют его для создания
checkpoint, bounded projection, принятия `TypedChildReport`, записи
`ChildReportRecord`, проверки `CollaborationMessage` и durable handoff-строки.
Поэтому одинаковый отчёт даёт одинаковые состояние, revision, budget,
`report_status`, `report_summary` (не длиннее 512 символов), provenance и
evidence locators независимо от входного пути; полный отчёт по-прежнему
ограничен 8192 символами на текстовое поле и 32 KiB сериализованного вывода и
остаётся в child store.

Pinned TeamSession загружается ограниченно: не более 64 сессий по последнему
обновлению и не более 64 KiB на сериализованный snapshot; листинг усекается, а
snapshot сверх лимита отклоняется до записи (`save_session` возвращает `false`).
Список протоколов ограничен 256 строками по 64 KiB. Отчёт ребёнка ограничен
8192 символами на текстовое поле и 32 KiB сериализованного вывода; в
parent-facing projection попадает только `report_status` из фиксированного enum
и `report_summary`, усечённый до 512 символов, — полный отчёт остаётся в child
store и не раздувает событие/журнал.

## Retained child contexts и mailbox

Retained child metadata принадлежит Core и scoped по parent. `RetainedChildV1`,
bounded follow-up и mailbox entries проходят fail-closed validation, canonical
hash и additive SQLite schema v37. Уникальность `(parent_id, child_id)`,
idempotency и parent sequence enforced SQLite; transcript не сохраняется.
Lifecycle retained отделён от terminal child run states. После рестарта
dispatched mailbox entries переходят в `unknown` и не повторяются вслепую.

IPC использует additive command tags 157–161 и event tags 25–26. OperationsPanel
получает только metadata: role/name, lifecycle, revision, activity, pending count
и stale/invalidated/delivery outcome.

## Agent Role Profiles v1 (план 46)

`evohime-core::agent_role_profiles` определяет versioned bounded profile с
objective, constraints, skills, tools, strategy, typed input/output contracts,
budget defaults и режимом `human`/`ai`. Profile revision и SHA-256 canonical
hash фиксируются в `ProfileSnapshot` на каждом runtime instance; stale revision,
duplicate и unknown outcomes остаются typed non-success.

Requested grants не являются authority. Перед effect Core вычисляет только
`parent grants ∩ policy ∩ registry ∩ requested`; human mode сохраняет обычную
approval boundary. Profile catalog хранится metadata-only в SQLite schema v47
(`agent_role_profiles` и immutable revisions), migration v46→v47 транзакционна
и использует общий backup-before-migrate path. Runtime instances и proposals
не персистируются; при restart catalog восстанавливается, а transient run не
повторяет side effect вслепую.

Authenticated additive IPC использует commands 193–194/event 47. Electron
показывает metadata-only «Профили ролей»: число профилей, Core state и
revision/hash metadata; raw prompts, credentials, executable code и hidden
reasoning не пересекают boundary. Profile operations ограничены `list/get/
create/revise/start/cancel` и проверяются Core.

## Team SOP Protocols v1 (plan 48)

`evohime-core::team_sop_protocols` provides bounded versioned TeamProtocol
contracts with Agent Role Profile refs, phases, handoffs, review policies and
immutable TeamSession snapshots. Schema v49 and authenticated IPC commands
195–196/event 48 are additive; Electron receives metadata-only projections.
The boundary excludes prompts, transcripts, credentials and executable tools.

## Human Work Items v1 (план 54)

`evohime-core::human_work_items` владеет durable typed Inbox в schema v53.
`HumanWorkItem` имеет versioned state machine `Draft → WaitingForHuman →
InProgress → Submitted → Accepted` с явными `NeedsRevision`, `Cancelled` и
`Expired`; optimistic revision, bounded instructions и `Text`/`Choice` response
schema проверяются в Core. Ответ, принятый от authenticated shell actor, —
только typed data: он не является approval, capability grant или tool identity.

Опциональная привязка к Team SOP использует pinned session/protocol hash и
принимается только для Agent Role Profile в `ExecutionMode::Human`; отсутствующий,
устаревший или AI-слот отказывается fail-closed. SQLite хранит текущее JSON
состояние и append-only metadata transition rows; общий migration ladder делает
backup-before-migrate. В v1 нет provider/tool/child dispatch: timeout даёт
`Expired`, restart восстанавливает лишь durable state и не создаёт completion.

Authenticated additive IPC command 203/event 52 и inline-карточка вопросов в
чате показывают bounded metadata (только когда есть активные вопросы); `get`
передаёт только typed user-visible instructions/response schema. Raw model prompt, hidden reasoning, credentials и approval payloads
исключены из projection.

## Task Worktree Isolation v1 (план 61)

Task worktree registry хранит Core-owned binding `task_id → worktree_id` с
versioned lifecycle `planned → ready → integrating → cleanup_pending` и
idempotency fence в SQLite schema v59. Approved tool `git_worktree_create`
создаёт bounded detached worktree только внутри repository workspace; ref
injection, arbitrary destination, merge, force/reset и push запрещены. Cleanup
не удаляет dirty worktree. При старте задачи Core использует binding только
после проверки `ready` и фактического существования root, поэтому checkpoint
и filesystem semantics применяются к конкретному worktree backend, а не к
primary checkout.

### Политика подготовки Git workspace: следующий этап

Существующий daemon Hive по-прежнему использует прежний режим изолированного
task worktree для зарегистрированных Git-проектов. При выбранном Git-режиме
ошибка создания worktree теперь останавливает запуск с
`hive_worktree_isolation_unavailable`, а не переводит его в исходный checkout.
Коллизия существующей ветки или каталога возвращает
`hive_worktree_existing_lease_requires_reconciliation`: прежние правки
сохраняются, ветка не сбрасывается, повтор требует проверки прежней квитанции.
Обычная зарегистрированная папка вне Git остаётся отдельным существующим
режимом, а не fallback после ошибки Git.

**Контракт, пока без подключения к runtime.** Чистые функции
`assess_root_workspace_policy` и `preflight_git_workspace_policy` распознают
точные поддерживаемые запреты новых веток/worktree, включая правила EvoHime,
а также отдельные строки-директивы
`<!-- evohime-hive: workspace=primary-main -->` и
`<!-- evohime-hive: workspace=isolated-worktree -->`.
Запрет имеет приоритет; неизвестные, отсутствующие или слишком большие
инструкции не дают новых полномочий. Это не универсальный интерпретатор
AGENTS.md. Изолированная подготовка дополнительно потребует существующего
разрешения Edit/Commit, проверки точного committed policy и live grant.

Следующий этап: единый Core-owned владелец канонического workspace для обычных
чатов и Hive, pin настроек/разрешений, безопасный отказ при dirty/unknown
состоянии, отдельная миграция legacy проектов. Для `primary-main` разрешённый
read-only не выполняет Git sync/switch; мутация без эксклюзивного владельца
отклоняется preflight. Этот контракт сам не запускает работу и не переключает
режим ранее настроенных проектов. Пока миграция не завершена, не заявляем,
что legacy daemon автоматически учитывает произвольные правила AGENTS.md.

### Черновики исполнителей и общий владелец: границы текущего этапа

`agent_git_change_sets::isolated_children::preflight` — чистая проверка
подтверждённых Core-квитанций: immutable project/parent/root/base SHA и
snapshot/dirty fingerprint, revision grants, полный список исполнителей,
scope, точный hash/absence каждого файла и проверенные предки пути.
Проверяются конфликты путей и предков, регистр Windows, dirty-файлы пользователя,
неизвестные/отозванные/отменённые состояния. Результат — упорядоченный
manifest и digest, без реальной записи, ветки, worktree, merge или publication.
На первом этапе принимаются только однозначные ASCII logical names;
поддержка Unicode/коротких имён Windows требует проверки канонической
идентичности, а не угадывания. Сам manifest не является разрешением на запись.

`core_coordinator_routing` сохраняет active task при запросе Stop до
завершения исполнителя и доступной очистки. При таймауте тот же future получает
cancel и ограниченное двухсекундное окно drain; итог остаётся timeout.
Если drain не подтверждён, сохраняются неизвестный durable run effect,
conflicted checkpoint и черновик, continuation блокируется. Worktree
отдельного чата не удаляется при активном/неизвестном detached workflow.
Это не доказательство завершения всех OS-процессов и не блокировка общего root.

Следующий вертикальный шаг — общий Core-owned canonical workspace writer
owner до подготовки Git для обычного чата и Hive. Идентичность должна
включать физически проверенный root, ancestor overlap и общий Git metadata
directory, а не только строковый project/memory id. Существующий per-run lease
не является workspace lease. Для daemon требуется аутентифицированная
Core-квитанция claim/prepare/dispatch/drain/integrate с exact project/task,
generation и grant revision; заявленная capability сама по себе не
доказывает полномочия. Cancellation/timeout не должны освобождать ownership
до реального drain; потерянная квитанция или неизвестный effect требуют
reconciliation, а не TTL takeover. Тем же owner закрываются прямые
commit/undo/checkpoint restore и остальные mutation entrypoints.
Только после проверки этого контура можно подключить mutable primary-main
с соблюдением AGENTS, реальные независимые черновики и одного интегратора с
общим проверенным commit/push по существующей политике публикации.
До этого процесса нет общего exclusive writer и полноценной параллельной
изоляции; legacy projects не мигрируются автоматически.

## Team Resource Budget v1 (план 62)

Team Resource Budget — отдельный Core-owned слой над существующими goal/run
лимитами. TeamBudgetPolicy содержит bounded total limits, per-role/per-phase
allocations, protected reserve, reallocation mode, wall-clock mode и
unknown-cost policy; canonical hash и version обязательны. TeamBudgetState
и append-only ResourceUsageEvent хранятся в SQLite schema v60. Повторная
запись usage idempotent, обновление state fenced optimistic version; restart
не сбрасывает counters. Unknown usage маркируется uncertain и не считается
нулевым.

Preflight складывает текущий spend, reservations и conservative estimate и
возвращает Allowed, UnknownCost либо BudgetBlocked; reserve доступен только
policy-разрешённым ролям/фазам. Reallocation не расширяет grants, requester
не может выдать budget себе, а downgrade provider/model идёт только через
существующие compatibility/resilience policies. IPC team_resource_budget и
Electron panel передают bounded JSON/metadata; renderer не владеет state,
accounting или effect.

## Message Intervention Policies v1 (план 110)

Before a Collaboration Bus delivery reaches recipient context, Core may evaluate
a versioned metadata-only hook policy. Hooks use deterministic priority ordering
and validate route, sensitivity, phase and idempotency guards. Verdicts are
typed (`allow`, `block`, `redact`, `redirect`, `escalate`); projection patches
are allowlisted strings, and failures are fail-closed. No interceptor can grant
capabilities, change sender identity, execute imported code or receive secret
payloads. The authenticated command/event and Electron panel expose only the
bounded verdict projection.

## Team Coordination Policies и Strategies v1 (планы 65 и 95)

TeamSpec и coordination policy принадлежат Core и versioned. Поддерживаются
RoundRobin, Selector, DirectedHandoff и RoleRouter. Core валидирует роли,
selector output, target и event refs; DirectedHandoff дополнительно требует
текущего owner. Loop/repeated-selection и team-turn limits являются частью
state machine. Policy state отдельно от transcript сохраняется в SQLite schema
v63 с optimistic version/idempotency; selection event — bounded metadata-only.
Coordination не запускает tools/shell и не расширяет child grants,
permissions или capability set. Authenticated IPC command 216/event 60 и
Electron developer panel показывают только Core projection.

Поверх этого policy-контракта план 95 добавляет versioned
`TeamCoordinationStrategy`: `RoundRobin`, `RuleSelector`, `ModelSelector`,
`HandoffSwarm` и `GraphDirected`. Core сначала фиксирует eligible roster из
TeamSpec, затем принимает от model selector только typed `ParticipantIdentity`
и отклоняет неизвестные роли. Для selector failure допускается только явно
записанный deterministic `fallback_role`; неявного выбора участника нет.
Swarm/graph переходы проходят проверку producer/consumer handoff из
immutable `ProtocolSnapshot` до dispatch. Strategy содержит
`session_id`/`protocol_hash`/revision, а `StrategySessionState` проверяет их
при каждом переходе; strategy и state сохраняются fenced/idempotently в
`team_coordination_strategy_snapshots`. Повторный выбор, последовательные
ходы и общий бюджет ограничены; route denial и stale snapshot не запускают
effect. Операция `select_strategy` использует существующий authenticated
command 216/event 60 и metadata-only Electron projection, поэтому новая
поверхность не создаёт capabilities и не переносит authority в renderer.

## Typed Agent Handoff Contract v1 (план 66)

`HandoffPacket` — Core-owned bounded transfer of task ownership between
logical agents/roles/child contexts. It carries objective, reason, summary,
checkpoint/artifact/evidence refs, open questions, blockers, run refs,
`ContextTransferSpec`, expiry and provenance; capabilities, credentials and
authority are never inherited. State transitions are
`Proposed -> Accepted -> Active -> Completed` with typed `Rejected`, `Expired`,
`Failed` and `Returned` outcomes. Every transition is actor/reason/version
fenced, duplicate delivery is idempotent, and pending state survives restart
in SQLite schema v64. Authenticated additive IPC command 217/event 62 and the
Electron developer panel expose bounded lifecycle metadata only.

## Team Coordinator v1 (план 79)

Team Coordinator — Core-owned bounded orchestration surface поверх уже
разрешённых team/workflow boundaries. `TeamWorkItem`, `DelegationProposal`,
`SpecialistQuery`, `ParticipantCandidate`, `CoordinationReview` и
`DecompositionProposal` имеют schema v1, IDs до 128 bytes, максимум 64 work
items, 32 candidates, 16 consultations/children, 3 reassignments и 32 active
assignments. Coordinator только предлагает решение: Core повторно проверяет
capability/output compatibility, roster, revision и gates, не создаёт роли,
grants или внешний runtime. Unknown/stale/busy/incompatible результаты
типизированы и не превращаются в blind retry.

Durable SQLite schema v75 хранит work items, assignments, consultations и
managerial decisions. Authenticated IPC command 229/event 74 и Electron Team
Coordinator panel передают только bounded projection; queue, roster/load,
assignments, consultations и escalation не вычисляются в renderer. Raw
prompts/outputs, credentials, grants и executable identities запрещены.

## Persistent Agent Organization Registry v1 (план 118, реализован 2026-09-04)

`PersistentAgent` — Core-owned durable identity, отделённая от
`AgentRoleProfile` и от конкретного runtime `run`. Запись содержит только
bounded metadata: стабильный id/revision, display name, exact role-profile
reference (id/revision/hash), application/workspace/workspace-set/project
scope, reporting parent, responsibility selectors, exact Goal references,
policy references, lifecycle status и content hash. Credentials, prompts,
transcripts, raw outputs, capabilities/grants и process handles не входят в
контракт и не сохраняются.

Lifecycle — `draft → active → paused|suspended → active` либо terminal
`retired`; история revisions и reporting changes сохраняется append-only.
Reporting graph проверяется до записи: self-link, cycle, missing/retired
parent и cross-scope edge отклоняются. `AgentGoalBinding` фиксирует exact Goal
revision и одну из ответственностей `owner`, `contributor`, `reviewer`.

`AgentAssignment` ссылается только на уже существующий task/run/team-session/
handoff. Новый scheduler, runtime или процесс из этого контракта не создаётся.
Перед execution Core строит `ExecutionAgentSnapshot` с pinned agent revision,
role-profile reference, reporting chain, optional exact Goal revision и
accountability hash; missing or mismatched references дают typed broken
binding, без fallback. Availability/activity — derived projection из
assignment и существующих `runs`; cost остаётся `unavailable`, пока в Core не
появится authoritative agent-keyed source.

SQLite schema v92 добавляет metadata tables, immutable revision history,
goal-bindings, assignments и idempotency outcomes. Migration 90→92 сначала
активирует ранее неисполнявшуюся migration 91 для Guided Calibration, затем
устанавливает registry v92 в одной транзакции с backup до миграции.

Authenticated additive IPC использует command 259/event 104, protocol major
1, bounded JSON, correlation/request id, owner scope, expected revision и
idempotency key. Shell принудительно передаёт actor `user`; Core принимает
только `user`/`core` и повторно проверяет actor, scope, revision, graph и
references. Renderer не предоставляет отдельную вкладку для этой служебной
проекции. При старте Core assignments с потерянным
source переводятся в `unknown_after_restart`; неизвестное состояние не
объявляется успешным и retired history не удаляется.

## Task Ownership & Lease Fencing v1 (план 130, MVP реализован 2026-09-09)

`task_ownership_lease_fencing` формализует проверку owner, generation и
deadline поверх существующих `run_leases`, `agent_run_leases` и child
checkpoint leases. Wrong owner, stale generation и expiry fail closed; новый
ownership store или blind retry не добавляются.

## Граница миров: Улей и обычные чаты

Улей (чат `hive-system-chat`, route hint `hive`) и обычные чаты — разные миры. Они могут работать параллельно и даже в одном каталоге, но не делят состояние выполнения:

- **Рабочий каталог.** Каждый зарегистрированный проект в `HiveSettings::projects` является самостоятельным миром Улья с собственной Королевой, стабильным `project_id`, отдельными допусками (включая `allow_self_tools` и `allow_autonomous_pulse`) и изолированной файловой границей; без выбранного проекта задача безопасно завершается с `hive workspace is not configured`, без отката на `current_dir()`.
- **Каталоги проектов.** Все зарегистрированные проекты равнозначны — существующие абсолютные папки; наличие Git не требуется. Для Git-папок Улей по возможности создаёт изолированный worktree, а для остальных работает непосредственно в выбранной папке. Отдельной настройки «исходников» нет: саморазвитие включается допуском `allow_self_tools` самого проекта.
- **Слоты задач.** Улей использует отдельный пул `hive_tasks`, чаты — `background_tasks`; исчерпание одного не блокирует другой.
- **Память.** Для Улья scope памяти и уроков — `task_memory::task_memory_scope_id(root, true)` (`hive-<hash>`), для чатов прежний `workspace_scope_id`.
- **Права.** Задача Улья выполняется в постоянной permission-сессии (`hive_permission_session`): чтение разрешено, запись, shell, git write, браузер и MCP требуют подтверждения. Глобальный режим рабочей папки чата (`permissionMode`) на Улей не влияет и наоборот.
- **Рабочая копия (Git worktree).** Если каталог задачи Улья — Git-репозиторий с `HEAD`, Core автоматически создаёт для задачи изолированный detached worktree в папке проекта `.evohime/worktrees/hive/hive-*` и направляет туда и `workspace_root`, и `eva_workspace_root`. Если папка не исключена из Git, Core добавляет её в локальное исключение проекта. Незавершённые worktree из прежней папки данных EvoHime продолжают учитываться после обновления.
  Чистый worktree удаляется после завершения задачи, только если у неё не осталось
незавершённых workflow-запусков: иначе он сохраняется, чтобы запущенные
королевой дочерние агенты могли дочитать тот же каталог. Dirty worktree
сохраняется всегда. В обычных чатах `eva_workspace_root` и профиль `queen` отключены.

## Королева-маршрутизатор и динамические ролевые агенты

Королева (`hive_world && agent_depth == 0`) работает как маршрутизатор и оркестратор. У неё нет собственного накопительного чат-контекста: задачи Улья стартуют с пустой историей разговоров (весь нужный контекст приходит в самом промпте), поэтому она только решает, что кому поручить, и не грузится прошлыми переписками. Прямые файловые инструменты (`read`, `write`, `edit`, `list_dir`, `glob`, `grep`, `mkdir`, `file_*`), остальные `git_*`, `bash` и `browser_*` исключены из её каталога. Единственное исключение — `git_push`, если проект разрешает автоматическую публикацию: Core предлагает его Королеве, но блокирует до наступления срока push. `delivery_requirements` не деградируют и закрываются структурированными отчётами дочерних ролей:

- **`hive_delegate_agent`** запускает специализированную роль (`researcher`, `planner`, `architect`, `implementer`, `tester`, `reviewer`, `releaser` или зарегистрированную пользовательскую роль) на глубине `1`. Read-only роли выполняются в изолированной read-only сессии; изменяющие, тестовые и релизные роли наследуют `session_id` Королевы, требуют непустой `plan_summary` (выводимый в `ApprovalRequired` при первом подтверждении плана) и записывают проекции `child.workflow` (`running` → `accepted`/`failed`) в журнал Core для отображения активных агентов в `HiveStateSnapshot`.
- До делегирования Core проверяет доступность фактического каталога исполнения. Три последовательных `NotFound` при файловом исследовании дочерней роли останавливают ошибочное поручение с кодом `hive_workspace_path_misses`; успешное наблюдение сбрасывает счётчик. Результат успешной роли сохраняется до ожидания визуальной доставки, а отказ получает отдельную безопасную трассировку с идентификаторами родителя и дочерней задачи.
- Независимые поручения встроенным ролям только для чтения в одном ответе Королевы выполняются параллельно. При пользовательском максимуме выше нуля Core соблюдает его и настроенные лимиты RPM активного провайдера. При максимуме 0 Королева выбирает число по сложности и независимым частям задачи, а Core ограничивает его настроенным RPM. Если RPM не задан, Core запускает все поручения из ответа Королевы без отдельного числового потолка. Режим публикации после каждого коммита сохраняет параллельность до момента обязательной публикации. Смешанные шаги с изменениями выполняются последовательно.
- **Очередь модели Улья:** Core допускает только один model call для маршрутов `hive` и `hive_fallback` одновременно (Королева и дочерние агенты). FIFO-очередь общая для всех запусков Улья в процессе Core, в том числе при замене gateway. Для успешного вызова по явно закреплённому маршруту не LiteRouter общий интервал 5 секунд отсчитывается от начала вызова: его собственное время уже занимает единственный слот. При ошибке, отмене, неизвестном маршруте и LiteRouter сохраняется прежняя пауза 5 секунд после завершения. Для LiteRouter `:free` (Basic) следующий бесплатный вызов этого провайдера допускается не ранее чем через 7500 мс после предыдущего бесплатного вызова; отдельный срок хранится под тем же mutex и не продлевает паузу других провайдеров. Внутренние HTTP-повторы бесплатных запросов LiteRouter на маршрутах Улья также ждут минимум 7500 мс после ошибки. Ожидание очереди не входит в per-call model timeout. При этом выполнение инструментов и делегирование остаются параллельными. Встроенные ограничения провайдера и cooldown продолжают действовать; общая очередь параллельности LiteRouter в `limit_windows` разделяется маршрутами Улья и обычными чатами, а HTTP `403` с `Too many concurrent requests` классифицируется как временный `provider_rate_limited` с адаптивной задержкой и ограниченными повторами без автоматического переключения модели или ключа. Обычные чаты используют только общую очередь провайдера, а не слот модели Улья.
- **Сессия ролевого агента:** у каждой пары «проект + роль» одна стабильная логическая сессия (`hive-agent-<hash>`), а не новая на каждый `child_task_id`. Core сохраняет в журнале разговоров промпт и финальный ответ завершённой задачи и загружает предыдущие сообщения в следующее делегирование той же роли, поэтому контекст не теряется между задачами. Для такой сессии каталог инструментов фиксируется по ролевому allowlist и не сужается формулировкой текущего промпта, а системный промпт и схемы инструментов остаются одинаковыми; это сохраняет префикс для провайдерского prompt cache. История ограничена теми же 40 сообщениями и 64 KiB, что и обычные чаты, а `context_ledger` пишет стабильный `session_id`. Одинаковые роли в параллельных задачах получают общий префикс, но каждая задача добавляет свой финальный ответ только после успешного завершения.
- В контекст исполнителя попадают два последних завершённых обмена с тем же именем в сессии роли, до 3 КиБ на сообщение. Журнал сохраняет историю всех исполнителей.
- В автономном цикле улучшения Королева работает без создания дополнительной цели чата. Итог проверяется на уровне Королевы. Дочерние поручения сохраняют проверки инструментов и разрешений. Политика публикации после завершения цели по-прежнему требует подтверждённой цели.
- Core передаёт между ролями одного запуска результаты проверок по фактическим исходам инструментов. `verified` и `diff_checked` учитываются отдельно. Для повторного использования должны совпасть HEAD, индекс и состояние изменённых и новых файлов до и после проверки и перед коммитом. Если снимок недоступен, зачесть проверку через этот механизм нельзя. Для релизной роли Core заранее проверяет через `git check-ignore` свободные пути временных скриптов, не изменяя правила Git; создание и удаление такого скрипта не меняет снимок tracked/untracked файлов. Произвольный `shell` не становится доказательством проверки. Состояние двух проверок и стабильность ревизии отдельно журналируются. Поле `commit_head` содержит новый HEAD после коммита релизной роли.
- **`hive_register_role`** регистрирует новую специализированную роль и её сектор в `persistent_agents` SQLite (`PersistentAgent`), после чего она сразу доступна для `hive_delegate_agent` и попадает в сектор 2D-сцены города Улья.

## Архипелаг архитектуры, пульс-визуализация и разделение модулей (планы 199–201, закрыты 2026-11-27)

- Модули городов синхронизируются из зарегистрированных checkout независимо от активности фонового наблюдения; повторный скан ограничен cooldown движка. Активная задача сохраняет движение пульсов, пока наблюдатель спит; отключённая автономность и ожидание лимита сохраняют паузу.
- **Разделение `evohime-core` и `evohime-hive`:** единственная общая точка между ядром и Ульем — крейт `evohime-hive-contract`. `evohime-core` не зависит от `evohime-hive` в `Cargo.toml`, не реэкспортирует внутренние модули Улья и не выполняет его runtime-задачи (реконсиляцию, расчёт `HiveStateSnapshot`, управление `hive_worktree` и наблюдение). Доработки Улья не требуют изменений в `crates/evohime-core/**` и поднятия `release-versions/core.txt`.
- **Карта архитектуры (`HiveCityMapSnapshot`):** `evohime-hive-daemon` (Level 1, read-only, без LLM и сборки) сканирует зарегистрированные `watched_repositories` с канонизацией путей, защитой от symlink escape и пропуском служебных каталогов (`.git`, `target`, `node_modules`, `.evohime`, `dist`, `out`, `build`). Первый проект становится столицей архипелага, остальные — городами-сателлитами. Снимок передаётся по owner-only control pipe Улья (`GetCityMap`, лимиты `MAX_CITY_MAP_PAYLOAD_BYTES = 256 KiB` / `MAX_CITY_MAP_FRAME_BYTES = 512 KiB`) в Electron (`hive-daemon-client.ts` -> `hive.getCityMap` -> renderer). Экран запрашивает снимок отдельно от Honeycomb runtime, показывает здания и районы выбранного проекта на карте и продолжает опрашивать daemon до окончания фонового сканирования. Встроенная карта EvoHime не подменяет карту выбранного проекта; ошибка сканирования отображает причину. Разовый таймаут не стирает последнюю готовую карту: daemon сохраняет её и повторяет сканирование на следующем проходе. Сканирование жёстко ограничено глубиной, числом файлов и временем, поэтому гигантский репозиторий не может надолго занять Улей: при выходе за лимиты карта остаётся прежней или честно помечается недоступной. Каталог `docs/` репозитория, если им не владеет другой модуль, становится отдельным зданием «Документация» (тип `docs`, район Docs). Для проектов без распознанного манифеста исходные каталоги (`app/`, `src/` и другие) определяются до добавления документации: одни лишь `docs/` не подавляют резервную карту исходников. Глубина сканирования ограничена 12 уровнями для вложенных пакетов Java/Kotlin; прежние лимиты числа файлов, размеров и времени сохраняются. Манифесты Gradle включены в отпечаток повторного сканирования. На панели нет декоративных дорог. Реальные модули расположены в цветных сотовых группах вокруг устойчивой орбиты агентов и золотого ядра Королевы (кольца — статические направляющие компоновки, не метрики). Границы районов зависят от числа модулей, а не количества файлов. Сотовые координаты общие для отрисовки, маршрутов и выбора. Фактические межрайонные зависимости идут по отдельным кольцевым дорожкам, не пересекая ядро; внутренние связи относятся к реальным модулям. Подсвеченные линии и движущиеся импульсы — фактические события; имена остаются у исходных узлов. Путь файлового импульса выбирается из проверенных по препятствиям вариантов, при равном допуске предпочтение отдаётся кратчайшему; скругление применяется только если не ухудшает проверку препятствий. Королева считается препятствием для файловых маршрутов. Дорожки зависимостей являются статической визуальной схемой, не сетевым трафиком. В режиме обзора автомасштаб учитывает реальные границы узлов, а подписи районов и агентов размещаются в пределах видимой области; при нехватке места полная информация остаётся в деталях выбранного узла. Заголовок Улья показывает выбранный проект независимо от активной папки обычного чата. Неоднозначное нулевое среднее время показывается как «—». На широком экране карта получает основную ширину; активные агенты вынесены в горизонтальную прокручиваемую полосу над картой, справа остаются активность и сводка. При узкой области карта, агенты и панель работы последовательно отображаются в одной колонке. Легенда берёт цвета из палитры реальных пульсов (чтение, запись, отчёт, анализ, решение); движущийся импульс показывает цвет фактического обращения. Нижняя полоса показывает заполнение настроенного минутного окна только при наличии данных, сохраняя исходные числа даже при превышении. Никаких изменений runtime, разрешений или допуска запросов. Для построения карты любого репозитория без запущенного демона служит детерминированный скрипт `evohime-hive-city-map <repo-root>` (bin крейта `evohime-hive`, тот же сканер `scan_island`): печатает JSON острова в stdout.
- **Карта города в сцене:** если Survey уже построил модули для выбранного Honeycomb-города, сцена показывает эту карту и её районы. `HiveCityMapSnapshot` служит резервом до завершения Survey; его live-скан не должен заменять сохранённые Survey-модули.
- **Пульс-визуализация (2D-рендер, `HivePulseScene.tsx`):** production-сцена — карта выбранного проекта с устойчивыми позициями агентов, ядром Королевы и цветными районами на орбитах. Модули и hit-test используют `clusterModuleOffset`. Маршрут строится в `pulse-journeys.ts` с проверками препятствий; свободный прямой путь остаётся первым выбором, кольцевые обходы используются ограниченно. Каждый маршрут отображает фактический `HoneycombPulseDispatch`: задача — «Королева → агент», ответ `report`/`analysis`/`decision` — «агент → Королева», файловый доступ — отдельный движущийся импульс между агентом и модулем. Имя и положение агента остаются у исходного узла. Неизвестный путь не привязывается к случайному модулю. Renderer не создаёт случайных поездок; one-shot в live-режиме, пауза и циклическая синтетическая симуляция Studio сохраняются. Точная адресация файлов остаётся в контракте Core/Hive.
- **Чтение карты.** Клик по агенту или его карточке выделяет маршрут и приглушает остальные узлы. Наведение на соту подсвечивает связанные модули. Цвет файловой операции обозначает чтение (голубой) или запись (янтарный). След на модуле затухает за 12 секунд активного времени. Путь доступен в карточке, если его передал демон. При отсутствии точного статуса агент показывает только занятость. Ошибки и завершения привязаны к идентификатору задачи. Эффекты Canvas не управляют задачами и не подтверждают доставку вместо демона.
- **Наблюдение.** Кнопка «На весь экран» разворачивает сцену, Esc возвращает панели. При запрете полноэкранного режима сцена занимает окно. Камера подстраивается под расположение кластеров до ручного изменения масштаба или перемещения. Кнопка «Вписать» снова включает автоматическое вписывание.
- **Выбор проектной карты:** `HoneycombCity.projectPath` связывает город с зарегистрированным проектом. Основной экран и Hive Studio показывают один выбранный город; переключатель на верхней панели меняет проект на карте. Для старых снимков без `projectPath` renderer принимает только однозначное совпадение имени города, иначе сообщает, что карта проекта не найдена.
- **Отображение активной работы:** сцена показывает активных агентов выбранного проекта по `project_id`. Живой агент сопоставляется с аватаром города по id, затем по имени/теме (по роли — только если имени нет), поэтому один активный агент даёт ровно один узел и не дублируется отдельным «снимком». Если постоянный аватар ещё не совпал по имени с активным агентом, на сцене временно показывается отдельный узел с его именем; чужой аватар не подсвечивается. Старые сведения без `project_id` используются только при одном проекте.
- **Модули и дома файлов (1 файл = 1 дом):** сканер демона переносит реальные пути файлов модулей в `CityBuilding.file_houses` (до 96 домов на модуль); дома файлов хранятся в SQLite (`hive_file_houses`, schema v3 с backup-before-migrate) и переносятся инкрементальными дельтами (`building.remodel`). На 2D-карте отдельное здание представляет модуль; число файлов учитывается в размере района, а конкретный путь — в карточке агента. Файловая поездка (`cargo=file_access`) отображается движением маркера агента «агент → кластер модуля → агент», а кластер определяется по модулю, владеющему файлом (путь из `fileHouses`, префикс `relativePath` или цель `toNodeId`).
- **Неблокирующая проекция передачи данных (Rust-сторона):** Core выполняет реальные инструменты независимо от поездок и анимации. В `hive_delegation.rs` уведомления отправляются через одну bounded FIFO-очередь (64 записи) в observation daemon, без ожидания IPC в исполнительном контуре и без `PollTripArrival`. При переполнении, конкуренции за очередь, устаревании более двух секунд или недоступном демоне визуальные события могут быть пропущены. Демон самостоятельно завершает истёкшие dispatch; безопасность, разрешения и выдача результатов остаются в Core.
- **Жизненный цикл аватаров агентов:** аватар сцены существует, пока его реальный агент активен или недавно работал. Демон Улья синхронизирует аватары с активными агентами (`stale_idle_agent_ids` + `retire_agent`): завершённый агент остаётся доступным для переиспользования, а после `AGENT_IDLE_RETIRE_TTL_MS` (30 минут) без работы удаляется из мира вместе со своим контекстом (его поездки убираются, опустевший сектор закрывается). Логическая сессия роли хранится отдельно от аватара и переиспользуется при следующем делегировании.
- **Пульсы делегирования и файлового доступа:** Core перед началом child run ставит уведомление о задаче, при файловых вызовах — о доступе, после сохранения и принятия отчёта — о возвращении результата. Эти уведомления best effort и не являются подтверждением результата, не задерживают запуск, чтение, запись, команды или завершение. Логические статусы и ошибки определяются журналом Core, а не прибытием пульса.

При отказе политики, повторных ошибках инструментов и исчерпании лимита шагов Core возвращает координатору ошибку выполнения. Координатор записывает итоговый сбой и закрывает журнал запуска.

## Выбор следующей работы

Hive передаёт до трёх найденных пунктов плана с путями и строками. Королева
проверяет выбранный пункт и использует сохранённое изучение и рабочие группы.
Для небольших задач доступны точечные чтения и объединение независимых операций.
При неудаче пункт снова становится доступным после паузы. Успешный ответ сам
по себе не отмечает пункт плана выполненным. Состояние публикации и проверок
подтверждается Core согласно настройкам проекта.

При передаче работы план исполнителя содержит выбранный пункт, критерии,
прочитанные пути и следующий шаг. При затянувшемся изучении Королева
уточняет недостающий участок или передаёт готовый план. Подтверждённый успех
CI для опубликованного SHA позволяет перейти к завершению по правилам проекта.


### Живая проверка Windows (24.12.2026)

На Core 917 пользователь включил автономность Королевы для SweetColony
без ручного задания. Два исследователя передали результат, затем архитектор
карты завершил работу. После закрытия окна (не выхода из приложения) те же
процессы Core и Hive оставались активны; начался второй самостоятельный Pulse.
Он выбрал тесты детерминизма генерации картин и выполнил публикацию.
Коммит [ec358f1](https://github.com/rkfsociety/SweetColony/commit/ec358f12ef996a8b4ed7f10158a9c1b914e502a6)
независимо проверен на GitHub, изменены два файла. Успешный запуск тестов и
CI проекта по этому наблюдению не подтверждены. Последующий Pulse начался
самостоятельно; повторное исследование карты и высокий расход контекста
требуют отдельной проверки. В 17:55:52 локального времени за три Pulse
наблюдались 98 ответов модели, 124 старта инструментов, 1 428 115 токенов,
зарегистрированных провайдером, без ошибки запроса. Это проверка закрытия
окна и перехода к следующему циклу, не доказательство работы после полного
выхода, сна или перезапуска компьютера.

### Адаптивная карта и Android

На Windows карта Улья (UI 520–521) превращена в интерактивную звёздную систему.
Ева — неподвижное солнце, реальные сектора проекта — планеты, принадлежащие
им модули — спутники. Сектора распределяются по нескольким планетным орбитам с одинаковым направлением и различным периодом; агенты движутся быстрее по внутренней орбите в ту же сторону. Отдельные спутники файлов создаются только из известных
путей индекса или действительных файловых dispatch; при выборе модуля
показывается ограниченное число индивидуальных путей. Привязка маршрута,
выбор и отрисовка используют одинаковые координаты. Планеты вращаются вокруг
солнца и собственной оси, агенты — по независимому внутреннему кольцу; при
отключённой анимации движение прекращается. Движение обликов не изменяет
backend-состояние, задачи, идентификаторы или время реальных событий.

Материалы планет, стабильная фотосфера звезды и детерминированная туманность
генерируются локально в Canvas и кешируются. Световой терминатор ориентируется
на солнце, а текстурный слой вращается отдельно от колец. Графический фон не
несёт смысловых событий. На ПК используются компактные подписи на фиксированных радиальных якорях: они следуют за объектом без смены стороны; при плотности применяются короткие позывные, а полные имена доступны при наведении и выборе. Android сохраняет лёгкую
реализацию без этих графических слоёв.

Android использует отдельное визуальное отображение имеющихся узлов в кольцах: внутренние сектора, внешние модули, агенты привязаны к владельцам. Раскладка не меняет ни координаты модели, ни реальный обмен данными; при смене состояния агента его позиция сохраняется. Пустая карта не занимает весь экран. Язык подписей определяется видимым языком страницы, а не системным языком телефона.

В обзоре Windows камера учитывает всю эллиптическую траекторию модулей, а не только их текущие положения. Длинные реальные маршруты могут дополнительно расширять обзор без перемещения центра; ручное управление масштабом сохраняется. Поворот кольца не меняет масштаб сам по себе.

В плотном обзоре Windows (от шести активных поручений) полные трассы уступают
место коротким следам движущихся кораблей. При выборе агента, в детальном виде
и при отключённой анимации видна полная трасса. Прямая используется при
свободном пространстве, иначе строится ограниченный касательный обход
физических тел. При изменении маршрута сохраняется нормализованный прогресс
соответствующего плеча dispatch. Минимальное визуальное плечо составляет 0,85 с; длинные полёты используют ограничение 360 мировых единиц/с. Поворот и движение корабля непрерывны, а след хранит его реальные визуальные позиции вместо пересчитанной траектории.
Отдельный диспетчер видимых кораблей разводит их на пересечениях; если в
кадре безопасной позиции нет, маркер временно не отображается, но сведения
о реальной задаче остаются в панели и цикл Core не задерживается.
Это визуальное разделение, а не физическая симуляция и не гарантия
математически непересекающихся всех траекторий.

Подписи в обзоре предпочитают внешнее направление от центра своего города, с запасным размещением по свободному пространству. Размер резерва вокруг агента и порядок подписей не зависят от его текущей активности; выбор и наведение по-прежнему выделяют приоритетный узел. Полные названия остаются доступны. Подписи и сами узлы не перемещаются вслед за пульсом.

При ширине рабочей области до 980 px Улей уменьшает высоту горизонтальной ленты агентов, оставляя имя и статус, а подробности доступны по выбору агента. Именованный CSS-контейнер рабочего пространства не позволяет локальным контейнерам отдельных карточек ошибочно включать компактный стиль в широком окне. При плотной карте с малым масштабом подписи сокращаются до инициалов и имеющегося числового суффикса; выбор или наведение возвращает полное имя, не меняя идентификатор агента. В обычном масштабе полные подписи сохраняются.

Исторический планировщик (до UI 520) вычислял для каждого неизменяемого PulseCityLayout координаты препятствий маршрутов (границы районов и центры модулей) вычисляются один раз и переиспользуются в проверках кандидатов и графе обхода. Поворот кольца создаёт другую раскладку и не наследует старые координаты. Отрезок отбрасывает только препятствия за пределами консервативной расширенной рамки; для остальных используется прежнее точное расстояние до отрезка. Выбор пути, направление и смысл импульсов остаются прежними.

В прежнем обычном обзоре (2–16 файловых маршрутов, до 180 модулей) второй ограниченный проход пробовал перестроить до трёх наиболее конфликтных путей относительно всех остальных. Изменение принимается только при строгом уменьшении числа пересечений, без увеличения какой-либо из категорий проникновения в препятствия и с ограничением длины. Общие стыки и совпадающие участки магистрали не считаются строгими пересечениями. Порядок и идентификаторы поручений не меняются; для больших карт сохраняется исходная трассировка. Это не гарантия математического отсутствия пересечений.

В UI 509 была предусмотрена дополнительная ограниченная групповая попытка
перестройки до шести конфликтующих файловых маршрутов. Она принимается
атомарно только при строгом уменьшении числа пересечений, без ухудшения
ограничений препятствий и длины. Траектория каждого поручения интерполируется
по его идентификатору dispatch, а не по общему идентификатору агента;
новое поручение не наследует чужой путь. При неизменной геометрии повторная
интерполяция не выполняется. Это визуальная оптимизация, не гарантия роста
FPS или изменения runtime; в одном синтетическом тесте 16 поручений
дополнительная попытка не уменьшила оставшиеся 23 пересечения.


Пульт Hive Studio обновляет снимок мира также при изменении паузы: на паузе
активные поручения исчезают с карты и орбитальный таймер остановлен, после
снятия паузы симуляция возобновляется. В живом стенде проверены переходы
16 → 0 → 16 агентов и карточки района и агента при масштабе 92%.
Это проверка синтетического стенда, не runtime установленной Евы.


UI 523 отображает агента как орбитальную станцию с металлическим корпусом
и 2–5 панелями по роли. Спрайт 192×192 кэшируется по роли и цвету состояния
(не более 48 вариантов), собственное вращение не поворачивает индикатор
состояния и подпись. Геометрия станции укладывается в радиус выбора 24;
координаты, идентификаторы поручений и обход препятствий не меняются.
Отдельная подсветка габаритов не представляет дополнительные события.

UI 524 исправляет расхождение визуального таймера с реальным положением
сглаживаемого корабля. Для поручений, ответов и файловых запросов строятся
маршруты между безопасными портами видимых объектов; неизвестный адресат
не заменяется центром или случайной точкой. Порты привязаны к текущей
вращающейся раскладке. Прогресс плеча удерживается у конца, пока видимая
позиция корабля не окажется в пределах 5 мировых единиц от точки стыковки
или обхода. Синтетический повтор начинается у отправителя без переноса
предыдущего хвоста; короткая вспышка подтверждает визуальную стыковку,
пунктир и кольцо показывают оставшийся путь и реальный порт. Тела планет
ограничены внутренней орбитой спутников. Если маршрут блокируется, корабль
ожидает или временно скрывается, не телепортируется. Исчезнувшее из реального
снимка поручение не изображается как продолжение вымышленного события.
Это только отображение настоящих dispatch, не изменение выполнения Core.
Hive Studio проверен при 16 агентах в масштабе 47% и 92%: записаны 60 и 80
кадров соответственно (4,50 и 6,40 с), просмотрены контактные листы движения.
Частота захвата не является измерением FPS. Регрессии проверяют реальные
порты поручения и ответа, файловый спутник, ожидание фактического прибытия
после перемещения адресата и удаление маршрута при его исчезновении.
CI ожидается; установленная сборка не проверена.


### Космос: орбиты по ролям и стабильная геометрия (UI 525)

Станции распределяются по реальным ролям (не по последнему поручению).
Для каждого присутствующего типа существует собственное кольцо; пустые
кольца не рисуются. Имена открываются при наведении или выборе, остаются в
карточках активных агентов. Материал станции соответствует роли, а
цвет текущего действия вынесен в подсветку и корабли. При изменении состава
орбитальные координаты интерполируются в полярных координатах, без
срезания пути через центральную звезду; маршрутизация и фактические
порты стыковки сохранены. Фон составлен из кэшируемых слоёв параллакса
без вспышек; режим reduced motion и пауза сохраняют неподвижный фон.
Карточки агента имеют фиксированную высоту в обычном и компактном
режимах. Лента, включая пустое и загрузочное состояния, не меняет
геометрию карты при появлении новой строки статуса. Кнопка лимитов
расположена рядом с моделью слева; раскрытие ограничено шириной панели.
В настройках три группы разрешений, доступная клавиатурная навигация.

На синтетическом стенде Windows визуально проверены 16 агентов, раскрытие
лимитов слева, новая панель настроек, последовательности 60 кадров 82%
(5,20 с) и 60 кадров 128% (5,70 с), контактные листы движения.
Частота захвата не является FPS. Проверка реальных смен состава/поручения
на установленной Еве и CI ещё ожидаются. Пауза отдельных проектов является
отдельным контрактом, а не переименованием разрешений.


UI 525 опубликован из `ef503914f1bceb786bfd0aa080e7a3fc9272d6f1`,
CI 51835109541, router 51834997996, совместимость 1252 (51835649400)
и все cache cleanup зелёные. Скачанный совместимый манифест совпал
с SHA-256 `c72662a6f97f54e3bff36de6a7cfc2b5fef783a48cd15aaff052154d3e221cb0`.
UI 525 и updater 175 совпали с хешами релизов. Живая установленная
версия ещё не повторно проверена.

### Пауза проекта, ограничение и доказательства дочерних задач

Core 933 / Hive 168 / Shell 239 / UI 526 добавляют хранимое множество
приостановленных стабильных идентификаторов. Старые настройки без него
остаются активными. Сохранение обычных настроек не может перезаписать
авторитетную паузу устаревшим снимком; операции pause/resume выполняют
ревизионное сравнение и запись. Планировщик пропускает приостановленные
проекты; daemon и Core перепроверяют состояние перед новой задачей,
делегирование также запрещено. Уже допущенные задачи завершаются без
принудительной очистки. Удаление остаётся отдельной операцией.
Интерфейс подтверждает паузу только по снимку Core, не по ACK.

В живом тесте Windows 25.12 в 20:45–20:54 UTC+2 зафиксированы 47 ответов
модели и 45 результатов инструментов. Одна физическая роль tester
получила три последовательных дочерних задачи: две были остановлены
по отсутствию прогресса, одна завершилась stalled после неуспешной
проверки. Не подтверждённые в журнале HTTP-коды не выводятся как факт.
Подсказки восстановления теперь основаны на реально предлагаемых
схемах: исключённый антициклом поиск больше не предлагается как
обязательное действие. Доверенная роль исследователя/ревизора требует
доказательств исследования, а tester — новой успешной фактической
проверки на той же ревизии. Требования Королевы к изменению, проверке,
коммиту и публикации не ослаблены; неподтверждённый тест остаётся
блокером. В тесте один локальный коммит, push и CI не подтверждены.

Также daemon фиксировал реальный сигнал лимита при несработавших
локальных окнах. Ранее рассчитывалась ближайшая граница, но ожидание
всегда использовало полный интервал наблюдения; это дало лишние 25–38
секунд. Новый расчёт выбирает ближайшее положительное ограничение
с минимальным ожиданием 1 с, при устаревшем/неизвестном сроке сохраняет
обычный интервал. Это только пробуждение для перепроверки, не обход
лимитов; телеметрия явно обозначает агрегатный модельный сигнал, не
приписывая ему конкретный HTTP-код. Добавлены регрессионные проверки.
CI и живой повтор новых версий ещё ожидаются.

### Базовые показатели отрисовки UI 525

Синтетический Hive Studio 25.12, Windows, Ryzen 7 3700X / RTX 3070,
canvas 1587×819, DPR 1, отрезки по 8 с, реальный rAF и время выполнения
renderFrame измерены временным dev-only пробником. Частота колеблется
из-за остальных процессов; это оценки ритма браузера, не GPU presented
FPS и не production-замер. На 5 агентах в стабильном приближении:
81,5 rAF/с, renderFrame median 1,4 ms / p95 2,0 ms / max 2,6 ms.
На 16 агентах в приближении: 80,7 rAF/с, median 3,2 ms / p95 4,4 ms /
max 6,7 ms. При смене сценария отдельные callback 71–170 ms; точный
источник длинных кадров требует профилирования. На паузе (0 busy)
677 вызовов renderFrame за 8 с, p95 1,5 ms. Общая группа процессов
ChatGPT с IAB (включает чат и его GPU process) 6,4–9,0% CPU от
16 логических потоков, 3D GPU 4,6–6,8%; не изолированное потребление
EvoHime. Heap пробной страницы 151–186 MiB наблюдался без вывода
о долговременной утечке. Цель: не перерисовывать статичную сцену
и уменьшить пики при создании кэшированных ресурсов, сохранив
детализацию и интерактивность. Временный HTML удалён; production
файлы не менялись ради замера.


Core 933/Hive 168/Shell 239/UI 526 опубликованы из
`e08b33fe4ce4c40b908453d6e4ceca8080735dff`; Core 51836388377,
Hive 51836394341, Shell 51836391301, UI 51836397116, router 51836315719,
Android 51836315724, совместимость 1253 (51838395511) и остальные
блокирующие workflow завершились success. SHA-256 скачанного манифеста
1253 `bf356c772c1c988b659b08fff0584d35e411897590d619355dac53ee2e9113d9`
совпадает с релизом. В 21:45–21:47 UTC+2 штатное обновление на физическом
Windows 173→175 и установка Core 933/Hive 168/UI 526 завершены без
ручного ремонта; recovery committed, status ready, marker отсутствует,
health healthy=true и shell.startup_connected. Установленные updater.zip,
Core и Hive совпали с SHA-256 манифеста 1253. Повторный запуск
автономных задач ещё не проводился.

### Оптимизация визуализации (UI 527)

Планировщик кадров запрашивает не более одного rAF, скрытая страница и
статичная пауза перестают запрашивать кадры без изменения данных.
Возобновление, изменение мира, выбор, наведение, зум, перемещение,
размер окна, тема и видимость инвалидируют кадр; reduced motion сохраняет
реальные незавершённые визуальные маршруты. Не изменены цели и
подтверждения задач.

Сохранено визуальное качество текстур: 224×224 исходный шумовой растр
используется повторно по точным hue/seed/terrain (LRU максимум 64,
приблизительно 12,25 MiB RGBA). Радиус влияет только на drawImage,
пиксельный алгоритм прежний. Не кэшируется неудачное создание контекста.
Внешние слои surface/shade переиспользуются между активным и обычным
состояниями планеты. Добавлены проверки планировщика и кэша.

Повторный синтетический замер на том же видимом холсте 1587×819, DPR 1:
пауза 677→0 renderFrame за 8 с, зум 128→160 обновился визуально,
после возобновления 16 агентов продолжили работу. Общие процессы
ChatGPT/IAB CPU 6,42→3,65%, 3D GPU 6,14→1,77% по окнам измерения.
В активной сцене 16 close p95 callback 4,4→3,2 ms, rAF частота
менялась 80,7→73,7; измерение не подтверждает рост presented FPS.
При профилировании 5→16 до кэша surface 28 расчётов по 23,83 ms
в среднем, max frame 148,5 ms; с кэшем max surface 0,1 ms и max frame
6,2 ms. 16→5 max frame 162→3,9 ms. Перестройка с новыми планетами
ещё дала один max 145,1 ms; холодная генерация не устранена. Синтетические
видимые режимы подтверждены, реальные production ресурсы и CI UI 527
ещё ожидаются. Временный инструмент профилирования удалён.

Проверка UI 527 сначала остановилась на типизации DOM-теста в Node
tsconfig. Тест перенесён в существующую DOM-группу `.test.tsx` без
изменения кода и проверок. Повторный запуск UI 51840065619, router
51839993032, совместимость 1254 (51840611255) и cache cleanup 51840873956
успешны; опубликован UI 527 из `3344096abfe03641651dfe1adc41822e6308d441`.
Физическая Ева обнаружила новое обновление; установка и повторный замер
отложены по просьбе пользователя, чтобы не мешать работе на ПК.

Физическая базовая нагрузка UI 526 на домашнем Windows: десять замеров
примерно по секунде, только группа процессов EvoHime, без активных агентов
или модельных вызовов. Средний CPU 0,15% в чате и 3,99% при открытом
Улье с остановленными пульсами (80% масштаб); GPU 3D 0,73% и 1,98%;
приватная память 322 и 460 MiB. Это исходная точка, не результат UI 527.

### Настройки Улья (UI 528)

В установленном UI 526 на Windows (2560×1392) реальное окно провайдеров
имело размеры 1000×544 и позицию y=424, а окно лимитов — 1000×1342 и y=25.
Переключение вкладок перемещало заголовок почти на 400 px. Поля лимитов
имели разные ширины и неодинаковое расположение подписей.

UI 528 сохраняет одну геометрию модального окна, закрепляет заголовок,
навигацию и строку состояния; прокручивается только активная вкладка.
Поля провайдеров и лимитов согласованы по ширине, подписи расположены
над полями; разрешения, маршруты, операции сохранения и API не изменены.
В Hive Studio добавлены синтетические проекты, разрешения, основной и
резервный маршруты (без реальных ключей, вызовов моделей или сохранения).

На видимом стенде проверены все три вкладки при 1440×900, 900×720 и
640×720: высота окна 820/684/694,4 px соответственно, координаты окна
и вкладок не менялись при переключении; scrollWidth равнялся clientWidth
на каждом размере. Прокрутка до нижних настроек в узком окне проверена.
CI сохраняет снимки и проверяет геометрию и отсутствие горизонтального
переполнения. Повторная проверка установленной Евы ожидается; локальная
production-сборка не выполнялась.

Общие настройки UI 528 разделены на шесть основных разделов и пять
расширенных. Последние свёрнуты при обычном открытии, доступны через
раскрытие, поиск и прямой переход; никакие функции не удалены. Реальные
скриншоты всех одиннадцати разделов UI 526 выявили смещение бегунков
переключателей, сжатое поле API и обрезанные поля диагностики. Исправлены
только представление и навигация, не разрешения и обработчики операций.
Добавлен отдельный dev-only Settings Studio с синтетическими версиями
модулей и без Electron bridge, чтобы CI проверял геометрию переключателей,
раздельные строки полей и действий, раскрытие и поиск расширенных разделов
на 1440×900 и 900×720. Повторный запуск реального приложения отложен по просьбе пользователя:
компьютер нужен ему самому.

UI 528 опубликован из `919f3562bed67b6310a941e4fb56ae4e4eb43ea0`.
В CI 51843924103 прошли 1345 тестов (10 пропусков), проверка протокола,
типизация, 22 снимка синтетических стендов и сборка/публикация. Визуальный
артефакт 17871551648: девять сочетаний вкладок/размеров Улья и восемь
снимков общих настроек; остальные пять — Улей и окно обновления.
Router 51843849498, совместимость 1255 (51844464733) и очистка кэша
51844655788 успешны; манифест проверил 25 модулей и bootstrap installer 81.
Снимки стенда визуально проверены в облаке, не на установленном Windows.
Локальные сборка и тесты не выполнялись; физический повтор после
обновления и измерение ресурсов остаются неподтверждёнными.

### Явный вход в общие настройки (UI 529)

По обратной связи пользователя прежняя кнопка с аватаром не объясняла,
что открывает настройки. В App и синтетических стендах используется
общий компонент SidebarAccount: одна кнопка с шестерёнкой и видимой
подсказкой, профиль не является кнопкой. В узком рельсе и Улье остаётся
только шестерёнка 44×44 px. Действие открывает тот же SettingsModal,
горячая клавиша и отдельные настройки Улья не меняются.
CI проверяет единственный доступный вход и открытие диалога в двух
размерах. Публикация и повтор на установленной Еве ожидаются.

## Android: единая история запусков (26 декабря 2026)

Core 935 / Android 215 опубликованы, CI зелёный: вкладка «Задачи» объединяет расписания, последние 40 доступных запусков и подробности точного run ID, включая историю удалённых расписаний. Карточка показывает реальное состояние, время, сохранённый итог, до 96 наблюдаемых событий ведущего агента и число пропущенных, числовые метрики, точный код остановки при наличии, отдельные подтверждения публикации и CI. Снимок сохраняется при окончании цикла; в первоначальном срезе во время работы доступны только фаза и статус. Старый запуск без записанного журнала не реконструируется. Это проверяемая история исполнения, а не выдуманная беседа; полная переписка дочерних агентов не обещана. Не сохраняются скрытые рассуждения, сырые аргументы/результаты инструментов, ключи или сессии аккаунта. Запрос публикации без финализированного плана остаётся blocked и сохраняет ограниченный фактический ответ; неопределённая публикация не повторяется. Набор предпочтительных инструментов лишь выбирается из уже разрешённых, физические бюджеты не увеличиваются. Живая приёмка ожидается.

### Текущие действия в истории активного запуска (Core 941 / Android 218 опубликованы)

В существующем `run_history` после проверки точного локального run ID и владельца можно получить тот же ограниченный снимок наблюдений, что будет сохранён в конце цикла, непосредственно из выполняющегося процесса. Проверяются совпадающие ID и корень хранилища; временный снимок допустим только при реально запущенном состоянии и отсутствии сохранённого снимка. Текущая фаза читается из того же источника. Сохранённая история и терминальные результаты имеют приоритет, чужая и завершённая задача не получает наблюдения активного агента. Не передаются скрытые рассуждения, результаты инструментов, аргументы, ключи или новые разрешения. Полный разговор и восстановление незаписанных действий после аварийного выхода не обещаются.

В той же карточке запуска показано, что наблюдения ещё не сохранены. Пока карточка открыта и приложение на переднем плане, обновляется локальный снимок каждые пять секунд; при ошибке остаются последние данные с предупреждением и более редкой повторной проверкой. Неизменившийся ответ не пересоздаёт карточку, при обновлении сохраняется позиция прокрутки, длительность задачи обновляется отдельно. После завершения, ухода с экрана или сворачивания опрос прекращается. Опрос не вызывает модель, GitHub, запуск, изменение процесса или повторную публикацию. CI зелёный, живая приёмка ожидается.

### Надёжная регистрация фонового запуска (Core 942 / Android 220 опубликованы)

Аудит выявил гонку: запоздалый результат чтения экрана Улья мог вызвать отмену системных wakeups уже после создания или возобновления расписания. Это подтверждённая проблема исходников, но не доказанная причина конкретного старого сбоя устройства. Теперь отрисовка не изменяет планировщик, а создание, включение, пауза, удаление и повторная сверка выполняются в одной последовательной секции сервиса. Сверка заново читает локальное состояние из Core, проверяет полноту и фактическое число включённых расписаний. Недоступный/некорректный снимок не отменяет wakeups; решение об отмене возможно только по успешному снимку без включённых расписаний. После старта приложения и завершения очередного OS wake состояние сверяется с тем же источником. Core по-прежнему проверяет разрешения, overlap и claim; процесс не повторяет неизвестную публикацию.

Core сохраняет в списке фактический ID и состояние даже при отсутствующем или повреждённом определении; такое расписание можно поставить на паузу и удалить, но нельзя возобновить, пока определение не исправлено. Старый снимок запуска не выдаётся за текущие настройки. Вкладка «Задачи» остаётся местом управления. Карта Улья показывает статус и историю, а начало цикла открывает форму на вкладке «Задачи». Если есть включённое расписание, но ОС не зарегистрировала периодический запуск, в «Задачах» предлагается восстановить регистрацию. Это регистрация существующего разрешённого расписания, не новое поручение и не гарантия времени запуска Android. Android 219 не опубликован из-за ошибки компиляции Java; версия 220 исправляет область видимости локальной переменной без изменения поведения. CI зелёный, APK опубликован, проверка установленного приложения ожидается.

### Устойчивый поиск файлов в GitHub (Android 222)

Предыдущий реальный тест Улья зафиксировал `github_invalid_path`; точное исходное значение аргумента в обезличенном трейсе отсутствовало. Аудит инструмента выявил, что допустимые для контекста дерева обозначения корня и `/` на конце директории могли порождать тот же отказ, а фильтры проверялись после запроса HEAD и полного дерева. Только `github_find_files` принимает точные корневые обозначения (`""`, `"."`, `"./"`, `"/"`) и один завершающий слеш корректной относительной директории. Возвращается канонический prefix, фильтры и форма привязки base_sha проверяются до сетевого обращения. Абсолютные и drive-пути, переходы `..`, `.git`, двойные слеши и недопустимые компоненты остаются запрещены; правила чтения конкретного файла и подготовки изменений не ослаблены. Идентичность turn-local cache использует ту же канонизацию, восстановление проверяет совпадение выданного префикса, репозитория, ветки и неизменяемого SHA. Это не новое разрешение или увеличение бюджета, а исправление совместимости аргументов. CI зелёный, APK опубликован и проверен; живой повтор теста ожидается.

### Ограниченная коррекция пути дерева после смены стратегии

При остановке поисковых инструментов после нескольких шагов без новых фактов Portable Core может оставить одну ранее разрешённую попытку `github_find_files`, только если именно этот запрос вернул `github_invalid_path` и ещё нет найденных путей дерева, подтверждённых фрагментов файлов, результатов поиска или выполненных изменений. Попытка исправления расходуется даже при повторении прежних ошибочных аргументов; одинаковый отказ по-прежнему не вызывает сеть. В одном ответе нельзя выполнить вторую попытку или предварительно запустить коррекцию в параллельной группе чтений. Проверка актуальных разрешений и существующие ограничения шагов, вызовов, объёма результатов и отсутствия прогресса сохраняются. После появления новых подтверждённых фактов применяется обычная стратегия без новой льготы. Адрес исходного ошибочного аргумента из теста Android 214 неизвестен; сценарии CI проверили исправление; причина конкретного сбоя не установлена. Core 943 и Android 223 опубликованы из одного коммита, все блокирующие CI зелёные; APK, Core и совместимый манифест проверены по хешам. [CI Android](https://github.com/rkfsociety/EvoHime/actions/runs/51897720941), [CI Core](https://github.com/rkfsociety/EvoHime/actions/runs/51897784749). Живой повтор на устройстве ещё не выполнен.

### Проверка выполняющегося CI (кандидат Android 224)

После подтверждённой публикации и readback первая полная выборка для
точного SHA и ветки может содержать незавершённые запуски либо пока не
содержать запусков. В этом случае опрос не прекращается сразу: максимум
пять наблюдений с паузой 30 секунд, в пределах прежней отмены и общего
лимита задачи. Неизвестный, неполный или несогласованный ответ не
подтверждает успех, три согласованных зелёных наблюдения по-прежнему
обязательны. Никаких дополнительных запросов к модели или повторных
публикаций на этапе ожидания. Следующему циклу предписано проверять
Actions текущего HEAD до выбора нового улучшения, а при сбое изучить
провалившиеся шаги и сначала исправлять ошибку. Это правило планирования,
не доказательство автоматического ремонта. Живой повтор и CI кандидата
ожидаются.

### Автономные задачи отдельно от карты (кандидат Android 225 / Core 944)

Вкладка «Задачи» — единственное место создания расписаний, их статуса,
паузы, удаления и истории конкретных запусков. Наблюдаемые лимиты модели
показаны рядом с выбранной моделью задачи и не подтверждают выбранный
ключ. Карта Улья сохраняет только карту, участников и рабочие пространства,
не дублирует расписания, промпты, кнопки и их фоновый опрос. Это перенос
интерфейса, не пересоздание расписаний или изменение прав.

Два физических запуска Android 223 зафиксировали HTTP 429. Кандидат
показывает локализованную причину в истории и действительный HTTP-статус
из ограниченной диагностики. Только ведущий агент может один раз
за цикл повторить именно отклонённый запрос после паузы от 60 до 120
секунд с учётом наблюдённого сигнала; более длинный сигнал, неизвестный
HTTP, исчерпание квоты и другие ошибки не приводят к автоматическому
повтору. Существующий таймаут задачи и механизм отмены не расширены.
Ни инструмент, ни публикация, ни успешный модельный ответ не повторяются.
Подробности: [аудит](../audit-android-project-ci-repair-2026-12-26.md).
CI и живая проверка кандидата ожидаются.


## Codex CLI: граница назначения (план 209, в разработке)

Codex CLI не является Model Gateway API-профилем: backend и модель
настраиваются отдельно. В первом этапе Core хранит только ограниченные
метаданные назначения в `hive_codex_sessions`; один thread не может принадлежать
двум заданиям. Переход к отправке turn защищён ревизией. Состояние неизвестного
исхода нельзя повторять автоматически. Для независимого аудита Codex может передать от двух до восьми поручений одним вызовом в пределах лимита Улья. При отклонении пакета до отправки Core сообщает допустимый максимум или недоступность режима. Проверки прав и независимости поручений сохраняются. При фактической доступности пакетного инструмента нативная инструкция требует сначала спланировать всё независимое множество, затем передать готовые поручения одним вызовом в пределах доступной ёмкости. При меньшем лимите используются ограниченные волны; одиночные операции остаются для зависимых и действительно единичных поручений. Журнал фиксирует тип запроса, фактическую объявленную ёмкость, число поручений и принятие адаптером без текста поручений. Принятие адаптером не означает запуск или завершение. Явный живой тест на Core 954 подтвердил пять одновременно работающих агентов; самостоятельный выбор пакета ещё требует повтора.

### Инструкция Королевы для проекта (Windows, кандидат)

В карточке зарегистрированного проекта Улья появился отдельный
раскрываемый редактор «Инструкция Королевы». Текст (до 8192 байт UTF-8)
читается по явному открытию редактора и сохраняется только по кнопке
с подтверждённой ревизией Core. Пустая инструкция снимает прежние
требования. При конфликте ревизии локальный черновик сохраняется до
осознанной перезагрузки. Core использует существующее durable
schema_configuration с отдельной областью от хеша project_id и проверяет
совпадение ID и сохранённого пути; смена или удаление регистрации не
переносит текст другому проекту. Общие сохранения настроек Улья не могут
затереть эту отдельную запись. При подтверждённом перемещении того же ID
редактор показывает пустой текст с прежней CAS-ревизией; пользователь
может сохранить новые правила, прежние не применяются. Несовпадение
trusted task root с текущей регистрацией отклоняется. При сохранении Core
сверяет и ревизию, и digest текущей регистрации, поэтому черновик, открытый
до перемещения, не переносится в новый каталог.

Новые задачи Королевы получают один снимок только инструкции своего
зарегистрированного project_id и исходной рабочей папки (не чужого
worktree). Королева сама включает нужные требования в существующие
typed поручения дочерним агентам; полный текст программно не дублируется.
Обычный AGENTS.md/project instruction snapshot, security policy,
permissions, подтверждения и явные условия публикации не меняются.
Инструкция не создаёт задачу и не предоставляет доступа. Пользователю
показано предупреждение: текст отправляется модели Королевы, в него
нельзя помещать пароли и API-ключи.

Приватное подтверждение чтения/сохранения коррелируется с IPC-запросом
аутентифицированного Shell. Текст не добавляется в обычный Hive snapshot,
общие renderer events или диагностический recent-event буфер. Системный
prompt по прежней политике provenance не копируется в model trace.
Хранилище настроек, его резервные копии и сама модель получают инструкцию
по штатной политике; не обещается абсолютная конфиденциальность текста.
Проверки CI и живая пользовательская приёмка кандидата ожидаются.

### Проверка перед фактическим коммитом

Если задача требует тест или diff-проверку, фактический вызов git_commit
не освобождается от проверки лишь потому, что лексический анализ не
выделил намерение commit. Неизменённые локальные требования сохраняются
до урезания каталога инструментов роли. Требование CI-only не превращается
в локальную сборку; сохранённые permissions не расширяются. Полный
immutable контракт требований родительской задачи между всеми ролями и
индивидуальный учёт параллельных изменений ещё требуют отдельной работы.
