# План 209.0 — Codex CLI для агентов Улья: отдельные сессии и lifecycle

Статус: Частично: отдельные долговечные Codex thread, live несколько агентов. Подтвердить точное восстановление/отмену после потери процесса и отсутствие смешения сессий.

## Исходный контекст checkout (до подключения Codex к Улью)

- Обычный чат уже умеет выбрать `codex_cli`; Core запускает `codex exec --json`
  как отдельный ограниченный task runner. Это не маршрут Model Gateway.
- Codex app-server сейчас используется Electron main для каталога моделей и
  состояния локального входа. До реализации этапа 209.1 не было отдельного владения Codex thread со стороны Hive.
- Hive daemon выбирает изолированный API route `hive`/`hive_fallback` и
  передаёт задачу Core. Child workflow уже имеет стабильные task IDs, typed
  requests/reports, grants, budget, leases, checkpoints и восстановление.
- В `hive_delegation.rs` функция `hive_agent_session_id` связывает историю
  API-агента с проектом и ролью между заданиями. Для Codex эта пара не уникальна
  на уровне назначения. В этапе 209.1 ключом привязки thread служит
  `child_task_id`, включая параллельные задания одной роли.
- Hive snapshot и OperationsPanel уже отображают активных агентов, роли,
  глубину, прогресс делегирования и статусы lifecycle.

## Цель

Добавить Codex CLI как явно выбираемый backend Улья. Core должен управлять
каждой Codex-сессией как отдельной сессией агента: не смешивать контекст разных
агентов, сохранять thread ID и восстанавливать безопасное продолжение после
отключения процессов. Улей должен показывать, какой агент и модель работают,
что происходит с сессией и чем завершилась задача.

## Предлагаемый продуктовый контракт

- API Model Gateway остаётся вариантом по умолчанию. Выбор Codex CLI — отдельная
  настройка backend для Улья, использующая локальный Codex CLI и его штатный
  вход; это не добавляет ключ ChatGPT или новый API-профиль.
- У каждого назначения агента есть свой Codex thread. Идентичность назначения
  закрепляется за `child_task_id`: retries/resume этого же задания используют
  его thread, соседние и последующие задания получают отдельные threads. Один
  thread никогда не разделяется между агентами.
- Для каждой сессии Core сохраняет thread ID, backend, модель, рабочий scope,
  состояние и временные метки. История переписки остаётся внутри Codex CLI;
  Core хранит только metadata и собственные bounded/redacted projections.
- Королева сохраняет Core-owned orchestration и typed delegation. Codex runtime
  работает для королевы и child-агентов только через разрешённый мост инструментов
  Core; если app-server не позволяет сохранить capability grants и project
  permissions, Codex route для такой роли закрывается, а не получает прямой
  unrestricted доступ к checkout.
- Ошибка, недоступный CLI, несовместимый протокол, отмена или неясный outcome не
  приводят к тихому переходу на API-маршрут. Результат отображается явным
  terminal/recovery status.
- Модель Codex выбирается из локального app-server. Usage, rate limits и
  ограничения подписки показываются только по доступным данным; неизвестное
  значение остаётся «нет данных», а не превращается в ноль или API-расход.

## Архитектура и границы

- Core владеет backend selection, thread identity, lifecycle, cancellation,
  checkpoints, recoverable outcomes и журналированием.
- Hive daemon остаётся клиентом Core и передаёт только типизированный выбор
  backend/route. Он не запускает Codex CLI, не читает Codex storage и не
  получает токены.
- Перед runtime-этапом нужно закрепить один owner Codex app-server. Целевое
  решение — Core управляет app-server subprocess и публикует каталог/состояние
  shell через IPC; это исключает двух независимых владельцев app-server и не
  переносит runtime-логику в Electron.
- Для файловых, shell- и hive-delegation действий Codex должен вызывать Core
  tools через ограниченный host bridge. Core повторно проверяет проектные
  разрешения, role/depth, grants, approval, worktree и scope каждого действия.
  Использование внутреннего файлового/shell executor Codex в роли, где такие
  действия не разрешены, запрещено.
- Snapshot остаётся производной bounded проекцией Core journal. Renderer не
  читает Codex rollout files, SQLite, tool payloads, prompts или credentials.
- App-server protocol является версионируемым внешним интерфейсом CLI. Нужно
  использовать поддерживаемые `thread/start`, `thread/resume`, `turn/start`,
  `turn/interrupt` и notification lifecycle; неизвестная версия/метод должны
  дать явный unavailable status. См. [Codex app-server protocol](https://github.com/openai/codex/tree/main/codex-rs/app-server)
  и [thread resume schema](https://github.com/openai/codex/blob/main/codex-rs/app-server-protocol/schema/typescript/v2/ThreadResumeParams.ts).

## Зависимости

### Блокирующие

- `evohime-core`: task routing, child executor, role grants, journal/checkpoints,
  process lifecycle и authenticated IPC;
- `evohime-hive-contract`: Hive backend setting, agent-session projection и
  backward-compatible serialization;
- `evohime-hive`: route selection и передача намерения Core без запуска модели
  или CLI в сервисе;
- `evohime-local-storage` только если существующие child checkpoints/event
  journal нельзя безопасно расширить для bounded Codex-session metadata;
- Codex app-server: модельный каталог, создание/возобновление thread, события
  turn и остановка текущего turn;
- OperationsPanel и карта Улья: read-only projection на существующих IDs и
  agent lifecycle.

### Блокирующий security gate

До включения backend нужно доказать, что Core сохраняет существующие Hive
permissions и role grants при каждом действии Codex. Если для этого нужен host
MCP/tool bridge, он входит в минимальный scope; prompt-инструкция «не выходить
за scope» не заменяет проверку Core.

### Опциональные

- открытие bounded agent-session inspector с timeline сообщений/действий;
- usage breakdown по модели, если app-server предоставляет достоверное значение;
- перенос долгоживущих threads с уровня task assignment на постоянный
  `persistent_agent_id` после подтверждённого связывания Hive child с persistent
  registry. Первый релиз не делит сессии между разными assignments.

## Этапы

- [Этап 1 — settings, contracts и durable session identity](./209-1-core-codex-cli-hive-agent-sessions.md)
- [Этап 2 — Core-owned app-server runtime, permissions и recovery](./209-2-core-codex-cli-hive-agent-sessions.md)
- [Этап 3 — typed projection и визуализация Улья](./209-3-core-codex-cli-hive-agent-sessions.md)
- [Этап 4 — verification, compatibility и release evidence](./209-4-core-codex-cli-hive-agent-sessions.md)

## Критерии готовности

- [ ] Codex можно явно выбрать для Улья, не меняя API provider profile и не
      используя API credentials.
- [ ] Параллельные агенты, в том числе одной роли, получают разные durable
      thread IDs; retry одного задания повторно подключается только к своему
      thread.
- [ ] Core контролирует start/resume/interrupt/final state и после restart
      различает safe resume, completed, interrupted и unknown outcome без
      автоматического повторения неопределённых side effects.
- [ ] Все действия Codex проходят существующие Hive project permissions,
      role grants, approval и workspace/worktree boundaries.
- [ ] Отсутствующий CLI, login, модель, несовместимый протокол, отмена и лимит
      дают понятный статус без silent fallback.
- [ ] Snapshot и UI показывают backend, модель, session status, текущую
      bounded activity, elapsed time и terminal reason для соответствующего
      агента; несколько одинаковых ролей не смешивают activity.
- [ ] Reconnect/replay восстанавливает корректную картину через Core projection;
      UI не читает Codex storage или SQLite.
- [ ] Существующий API provider route, его изоляция, quota, usage и fallback
      не меняют поведение при отключённом Codex backend.

## Non-goals

Чтение или копирование access tokens/cookies ChatGPT; превращение Codex CLI в
OpenAI-compatible API endpoint; общий Codex thread для нескольких агентов;
параллельный API fallback после отказа Codex; сохранение второго transcript
store в SQLite; настройка CLI через renderer; неподтверждённый per-agent billing;
переписывание обычного чата, его текущего `codex exec --json` route или Hive
orchestration/delegation engine.

## Проверки и закрытие

Этап 4 должен покрыть fake app-server protocol, старые/новые Hive settings,
thread identity при параллельных child tasks, capability denial, cancellation,
reconnect, restart recovery, duplicate dispatch prevention, unknown outcome и
UI projection. Все локальные compile/test/e2e команды запрещены правилами
корневого `AGENTS.md`; CI после разрешённого push подтверждает сборку и тесты.
Перед выпуском обновляются канонические Hive/provider документы, версии и
release notes затронутых модулей, проверяется manifest и сохраняется release
evidence.
