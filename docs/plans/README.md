# Планы реализации

Каталог `docs/plans/` содержит только незавершённые implementation contracts.
Обновлено: 2026-11-29. Наличие комплекта `NN-0` ... `NN-4` означает, что
направление ещё не закрыто; статус реализации не выводится из одного файла
плана.

## Источник статуса
Подтверждённое состояние checkout находится в [`../current-state.md`](../current-state.md),
архитектурные контракты — в [`../architecture.md`](../architecture.md) и [`../architecture/`](../architecture/), а
проверки поставки — в [`../release-evidence.md`](../release-evidence.md).
Эта страница является каталогом незавершённых направлений и не дублирует
таблицы реализации.

## Закрытые направления
Временные plan-файлы закрытых направлений удалены после переноса их контракта
и evidence в канонические документы. К закрытым относятся планы `01–181`,
`183`, `189–190` (включая `144`), `192`, `196`–`202` и `204`; планы `127–130` закрыты как MVP-контуры
с явно сохранёнными `unavailable` deployment/adapter gates. Их отсутствие
из каталога не означает отсутствие контракта: он находится в
`architecture.md`, `docs/architecture/*.md` и `current-state.md`.

## Активный каталог
Все перечисленные ниже направления имеют этапы `0–4`. Ссылки ведут на overview
этапа `0`; его блокирующие и опциональные зависимости являются источником
порядка реализации.

| План | Тема | Состояние |
| --- | --- | --- |
| 184 | [Core-owned Execution-Trace Evaluation](184-0-core-execution-trace-evaluation.md) | active; trace contract/legacy digest есть, 184.2 capture не подключён |
| 185 | [Core-owned Behavioral Simulation Harness](185-0-core-behavioral-simulation-harness.md) | active; исторический источник issue #161; blocking dependency 184 |
| 186 | [Core-owned Local Typed-Decision Fast Path](186-0-core-local-typed-decision-fast-path.md) | active; исторический источник issue #162 |
| 187 | [Core-owned Windows Native Computer Use](187-0-core-windows-native-computer-use.md) | active; исторический источник issue #163; blocking dependencies 184–185 |
| 188 | [Core-owned Research Experiment Tree](188-0-core-research-experiment-tree.md) | active; исторический источник issue #164 |
| 191 | [Core-owned tool surface hardening и доставка skills агенту](191-0-core-tool-surface-and-skill-delivery.md) | active (частично реализован); tool schemas, `git_commit`, фильтрация `browser_session_*` и RU-токенизация сделаны, открыта доставка skills (`skill_context`) и 191.3–191.4 |
| 193 | [Agent Coordination, Loop Guards и Session Recall](193-0-core-agent-coordination-loop-guards-and-session-recall.md) | active; анализ DeepSeek Harness, audit checkout и trace evidence 2026-11-17 (лимит шагов маскировался как completed) |
| 194 | [Background Jobs Control Center](194-0-core-background-jobs-control-center.md) | active; UX/IPC поверх реализованного background-execution/v1 |
| 195 | [Capability Extensions и Workflow Composition](195-0-core-capability-extension-and-workflow-composition.md) | active; declarative extension поверх существующих owners |
| 203 | [Фактический перенос вызовов из `evohime-core` в внешние сервисы и очистка микроядра](203-0-core-service-migration-and-cleanup.md) | active; 4 волны переноса логики/тестов, переключения на `ModuleRegistry` и удаления старых модулей из `evohime-core` |
| 205 | [Пользовательская поверхность запланированных задач](205-0-core-scheduled-tasks-user-surface.md) | active; создание расписания из пресета, история запусков, чат автозадачи в левой панели |
| 207 | [Стеклянный интерфейс оболочки](207-0-shell-glass-ui.md) | active; 207-1 основа и 207-2 видимое стекло готовы, 207-3 мелкие поверхности и светлая тема в работе |
| 206 | [Королева на каждый проект](206-0-hive-per-project-queen.md) | active; план перепроверяется, к реализации не приступали |

Незавершённые numbered plans: `184–188`, `191`, `193–195`, `202`, `203` и `205`.

Номера `149–172`, `182–183` и `196–201` являются закрытыми идентификаторами очереди.
Пропуск `144` намеренный: это закрытый план модульного обновления. Новая
работа получает следующий свободный номер только после проверки дубликатов и
зависимостей; следующий номер — `206`, текущий active catalog — `184–188`,
`191`, `193–195`, `202`, `203` и `205`. Номера issues в активных планах — исторические
идентификаторы постановок и не являются текущим источником статуса или
критерием закрытия.

## Формат этапов
Имя файла имеет формат `NN-M-slug.md`:
- `NN` — номер направления;
- `M = 0` — scope, контракт, ограничения и зависимости;
- `M = 1` — Core-контракт, schema и storage;
- `M = 2` — runtime-интеграция и recovery;
- `M = 3` — IPC, client projection и UI;
- `M = 4` — verification, release evidence и закрытие.

Этапы одного плана выполняются `0 → 1 → 2 → 3 → 4` после принятия overview.
Блокирующая зависимость от более позднего номера запрещена. Каждый этап
обязан разделять blocking и optional dependencies, изменяемые контракты,
recovery, verification, rollback и release evidence.

## Правило закрытия
План закрывается только после кода, integration, recovery, typed IPC/UI при
наличии, тестов, security/release evidence и обновления канонической
документации. После закрытия:
- контракт переносится в доменный файл [`../architecture/`](../architecture/) (один домен — один файл; новый домен — новый файл), а [`../architecture.md`](../architecture.md) меняется лишь при изменении границ, процессов, инвариантов или карты;
- фактический статус — в [`../current-state.md`](../current-state.md);
- проверки — в [`../release-evidence.md`](../release-evidence.md);
- временные plan-файлы удаляются из этого каталога.

Старая ссылка на удалённый plan-файл не является доказательством незавершённой
работы: её нужно заменить ссылкой на канонический документ.

## Стыковка направлений
- `122` остаётся владельцем verification evidence для `124`, `135`, `136` и `140`;
- `134` предоставляет resource-pressure signals для runtime-направлений;
- `130` владеет lease/fencing, а `132` использует этот уже закрытый контракт;
- `131` и `137` не создают параллельные registries;
- `121`, `125`, `128` и `129` используют единый gateway/resolver;
- `138` не создаёт второй механизм обновлений и использует контракт `144`;
- `193` расширяет existing agent organization, TeamSession, child handoff,
  EventJournal и memory/context owners;
- `194` использует background-execution/v1 и не создаёт второй scheduler;
- `195` использует existing capability, skill, workflow и component updater
  owners; arbitrary executable plugins запрещены;
- `196` задаёт единый канонический лексикон tool id (`^[a-z][a-z0-9_]*$`,
  разделитель `_`); планы `191–195` и `197` используют только канонические id;
- `197` изолирует провайдера, модель, `PermissionMode` и опционально `git worktree`
  на уровне чата (`SessionBinding`) внутри одного Core, проходя через
  `ModelGateway` privacy gate (`181`), общий `task_worktree_isolation` (`188`),
  наследование для `child`/`TeamSession` (`193`) и проекцию `194`.
- `205` использует существующие `automation_store`, `automation_scheduler` и
  poll-цикл Core и не создаёт второй планировщик; авто-чаты принадлежат
  shell-состоянию (`chats.json`), Core о чатах не знает; расписание хранит
  ссылки на пресет, а не значения credentials.

## Проверка
Перед реализацией overview и после каждого этапа сверяйте план с кодом,
`AGENTS.md`, [`../architecture.md`](../architecture.md), security policy и
release workflow. Минимальный gate: ссылки разрешаются, `git diff --check`
проходит, а критерии этапа подтверждены свежими тестами.
