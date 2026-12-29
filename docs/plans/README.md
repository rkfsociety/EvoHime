# Планы реализации

Каталог `docs/plans/` содержит только незавершённые implementation contracts.
Обновлено: 2026-12-29. Наличие комплекта `NN-0` ... `NN-4` означает, что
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
`183–184`, `189–192` (включая `144`), `196`–`202`, `204` и `206`–`207`; планы `127–130` закрыты как MVP-контуры
с явно сохранёнными `unavailable` deployment/adapter gates. Их отсутствие
из каталога не означает отсутствие контракта: он находится в
`architecture.md`, `docs/architecture/*.md` и `current-state.md`.

## Активный каталог
В очереди 22 направления с этапами `0–4`. У плана 203 есть также этап 203.5. Ссылки ведут на overview
этапа `0`; его блокирующие и опциональные зависимости являются источником
порядка реализации.

| План | Тема | Состояние |
| --- | --- | --- |
| 185 | [Core-owned Behavioral Simulation Harness](185-0-core-behavioral-simulation-harness.md) | active; исторический источник issue #161; blocking dependency 184 |
| 186 | [Core-owned Local Typed-Decision Fast Path](186-0-core-local-typed-decision-fast-path.md) | active; исторический источник issue #162 |
| 187 | [Универсальное управление ПК Windows (Computer Use)](187-0-core-windows-native-computer-use.md) | active; API/CLI/UIA/visual GUI, cross-app tasks, verified skills, text/free routes; исторический источник issue #163; blocking dependencies 184–185 |
| 188 | [Core-owned Research Experiment Tree](188-0-core-research-experiment-tree.md) | active; исторический источник issue #164 |
| 193 | [Agent Coordination, Loop Guards и Session Recall](193-0-core-agent-coordination-loop-guards-and-session-recall.md) | частично реализованы контроль повторных чтений, ранняя смена стратегии, сохранение инструментов восстановления, статус `budget_exhausted` и раздельные статусы UI. Нужны повторные прогоны 2026-11-17 и Kimi 2026-12-22; GLM 885/886 partial, Core 887 опубликован, CI пройден; живой повтор ещё открыт |
| 194 | [Background Jobs Control Center](194-0-core-background-jobs-control-center.md) | active; UX/IPC поверх реализованного background-execution/v1 |
| 195 | [Capability Extensions и Workflow Composition](195-0-core-capability-extension-and-workflow-composition.md) | active; declarative extension поверх существующих owners |
| 203 | [Фактический перенос вызовов из `evohime-core` во внешние сервисы и очистка микроядра](203-0-core-service-migration-and-cleanup.md) | active; волны 1–2 выполнены по существу, этап 203.5 закрыт, переносы волн 3–4 и очистка зависимостей продолжаются |
| 205 | [Пользовательская поверхность запланированных задач](205-0-core-scheduled-tasks-user-surface.md) | active; создание расписания из пресета, история запусков, чат автозадачи в левой панели |
| 208 | [Автоматическая калибровка лимитов моделей](208-0-core-adaptive-model-request-limits.md) | Core 878–885: точные scoped markers, durable estimates и изоляция cooldown; автоматический admission и связь с общим физическим лимитом открыты |
| 209 | [Codex CLI для агентов Улья: отдельные сессии и lifecycle](209-0-core-codex-cli-hive-agent-sessions.md) | active; [работа Codex CLI подтверждена](../audit-hive-desktop-session-2026-12-26.md), одновременное выполнение нескольких поручений требует проверки |
| 210 | [Eva Device Hub: Android, LAN, USB и Bluetooth](210-0-android-device-hub.md) | active; только план, реализация не начата |
| 211 | [EvoHime Local Intelligence](211-0-evohime-local-intelligence.md) | 0 из 14 этапов принято. Аудит, локальные модели, гибридная маршрутизация и Hive |
| 212 | [Безопасное обновление Android](212-0-android-update-safety.md) | Реализованы загрузка и проверка APK, системный PackageInstaller с подтверждением; приёмка на устройстве открыта |
| 213 | [Полный визуальный редизайн EvoHime: единый интерфейс и настройки Улья](213-0-desktop-ui-coherence-and-hive-settings.md) | active; живой аудит UI 545 выявил U01–U17, реализация не начата. Первая поставка — настройки Улья |
| 214 | [Роли Улья: независимый выбор модели и уровня рассуждений](214-0-hive-role-models.md) | active; план, первая реализация — прямой Codex CLI, без смены backend/квот; автономный запуск и CI должны быть исправны |

| 215 | [Проверяемая память проектов Улья](215-0-hive-verified-project-memory.md) | planned; целевая выборка, актуальность и уникальные подтверждения; живая проверка памяти открыта |
| 216 | [Долговечный граф задач Улья](216-0-hive-durable-task-graph.md) | planned; готовые независимые задачи, сохранение принятых этапов и точечное восстановление |
| 217 | [Изолированные исполнители и интеграция](217-0-hive-isolated-implementation-integration.md) | planned; безопасное параллельное изменение, проверяемая интеграция и публикация |
| 218 | [Текущая цель и этапы задачи в Улье](218-0-hive-current-goal-and-task-checklist.md) | partial; первая реализация, Адам; Core-проекция фактов, карточка цели, вкладка «Задача», история точного запуска и Android |
| 219 | [Кинематографическая космическая карта Улья](219-0-hive-cinematic-cosmos.md) | partial; первая реализация, Адам; локальная Canvas2D графика, материалы, маршруты, визуальная и измеримая приёмка |
| 220 | [Постоянные специалисты проекта Улья](220-0-hive-project-specialists.md) | planned; ручное создание, приоритет Королевы, индивидуальные инструкции и модель; шаблоны отложены до ручной приёмки |

Незавершённые numbered plans: `185–188`, `193–195`, `203`, `205`, `208–220`.

Номера `149–172`, `182–183`, `191`, `196–202`, `204` и `206`–`207` являются закрытыми идентификаторами очереди.
Пропуск `144` намеренный: это закрытый план модульного обновления. Новая
работа получает следующий свободный номер только после проверки дубликатов и
зависимостей; следующий номер — `221`, текущий active catalog — `185–188`,
`193–195`, `203`, `205`, `208–220`. Номера issues в активных планах — исторические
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

Дополнительный этап [203.5](203-5-core-service-migration-and-cleanup.md) завершил делегирование адаптеров workflow в рамках волны 3.

Основные этапы одного плана выполняются `0 → 1 → 2 → 3 → 4` после принятия overview.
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

- `215` развивает существующих владельцев памяти, Survey и областей доступа; не создаёт второй memory store.
- `216` использует существующие TeamCoordinator, lease/fencing, журналы и resource budgets; не создаёт второй scheduler. Поддержка прямого Codex проверяется по 209, лимиты — по 208.
- `217` расширяет подтверждённый контракт Git change sets, изоляцию и собственника workspace; использует допуск независимых задач 216, не обходит разрешения и CI.
- `218` использует фактический Core-контракт плана 216, существующие механизмы истории 194/205, доставку 217 и визуальную систему 213; без полного достоверного плана не выводит числовой прогресс.
- `219` развивает существующую Canvas2D сцену, маршруты, labels, scheduler и Studio; не меняет runtime и не дублирует общую компоновку 213/218.
- `220` развивает existing PersistentAgent/AgentRoleProfile, project scope и Hive delegation; использует работающие контракты 209/214/216/217 без второго реестра, scheduler или backend. Шаблоны только после живой ручной приёмки.

## Проверка
Перед реализацией overview и после каждого этапа сверяйте план с кодом,
`AGENTS.md`, [`../architecture.md`](../architecture.md), security policy и
release workflow. Минимальный gate: ссылки разрешаются, `git diff --check`
проходит, а критерии этапа подтверждены свежими тестами.
