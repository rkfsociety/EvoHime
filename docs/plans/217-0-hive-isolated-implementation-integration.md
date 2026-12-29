# План 217. Параллельная реализация Улья с изолированными исполнителями и единой интеграцией

Статус: **план; существующая изоляция и preflight — основа, сквозная параллельная интеграция не принята**. Цель: несколько исполнителей
могут одновременно вносить независимые изменения одного проекта, Королева
координирует зависимости, один уполномоченный интегратор формирует итог,
отдельный проверяющий оценивает результат, а релиз публикуется ровно
один раз по правилам проекта. Не обещать максимальную загрузку ради
числа агентов: допускается только действительно независимая готовая работа.

## Подтверждённое исходное состояние (7f0eba00)

Канонический [контракт Улья](../architecture/hive.md) содержит:
- Task Worktree Isolation v1 (61): Core-owned registry
  `task_id → worktree_id`, lifecycle `planned → ready → integrating →
  cleanup_pending`, detached checkout, durable claim до эффекта,
  exact base, idempotency и CAS; dirty/unknown worktree не удаляется.
  Hive daemon также готовит отдельный task worktree. Это изоляция одной
  задачи, не каждого изменяющего дочернего исполнителя.
- `agent_git_change_sets::isolated_children::preflight`: чистая
  проверка квитанций и manifest/digest, exact project/base/grant/путь,
  hash/absence, ancestor/case и dirty conflicts. Не выполняет запись,
  merge, publication и не выдаёт grant.
- Task Ownership & Lease Fencing v1 (130): owner/generation/deadline
  поверх run/agent/checkpoint leases. Per-run lease сам по себе не
  эксклюзивный writer canonical repository. Неизвестный эффект и drain
  не должны освобождать ownership.
- Read-only child batch уже может работать параллельно; изменяющие,
  тестовые и релизные роли наследуют контекст разрешений Королевы.
  В документации явно открыт общий canonical workspace writer owner
  и реальное применение независимых черновиков.
- Git-подготовка должна учитывать committed/live правила проекта;
  `preflight_git_workspace_policy` распознаёт лишь перечисленные
  директивы, не является универсальным интерпретатором AGENTS.

## Целевой контракт и границы

Один Core владеет admission, repository identity, generation, durable
integration/publication receipts, существующим journal/storage и gates.
Hive наблюдает/предлагает через существующие аутентифицированные IPC;
не создаёт второй lock registry, queue или непосредственный merger.
Queen формирует DAG (216); ready independent write sets закрепляются
до запуска. У каждого mutable child отдельная verified checkout и
ограниченный write grant; общая политика лимита проекта и текущий
backend/admission ограничивают фактические одновременные назначения.
API, shell, direct commit/undo/restore и обычные чаты не обходят общий
owner. Worktree — разделение файлов, а не самостоятельный security
sandbox и не повод выдать произвольный shell/git доступ.

Первый поддерживаемый scope — Git с точным подтверждённым базисом и
разрешённой проектом изоляцией. Для non-Git, вложенных/неоднозначных
путей, несовместимого AGENTS, отсутствующего или непроверяемого remote
явный unsupported/conflict; не откатываться к параллельной работе в
общей папке. Local-only проект может сохранить черновики без обещания
публикации; отдельный будущий контракт non-Git не входит сюда.
Правила репозитория важнее удобства: EvoHime требует main, module
versioning и CI-only; никакие новые refs/ветки/worktree против явного
запрета не создаются. При таком запрете параллельные writers недоступны
до согласованной безопасной политики, read-only делегация сохраняется.

Не изменять локальный пользовательский checkout вслепую, не выполнять
reset/stash/force push/force cleanup, не обходить права и не расширять
действующее разрешение на commit/push. Все задачи и зависимые тесты
проверяются по exact integrated tree; reviewer не оценивает сам себя,
не принимает ответ агента за доказательство и не публикует.
Доставка: source commit/remote ref/CI/release являются отдельными
проверяемыми этапами, не считать локальный commit или enqueue успехом.
Доработка существующего однописательного пути и возможность отключения
нового режима сохраняются.

## Зависимости и границы

Blocking: план [216](216-0-hive-durable-task-graph.md) (typed DAG,
ready set, dependency/fan-in), существующий контракт 61/130/62, текущие
permission/change-set/session isolation и реальные review/release gates;
для прямого Codex executor — подтверждённые bounded isolation/lifecycle
209. Не ждать несвязанные будущие backend-маршруты.
Optional: [215](215-0-hive-verified-project-memory.md) для расширенного планирования/знаний проекта, 193 для общих
coordination policies, 213 интерфейс, 214 role model selection. Не
привязывать безопасность к выбранной модели.

Официальные источники — ориентиры, не доказательства реализации:
[Anthropic: изолированные Git-копии, task locks и отдельные проверяющие](https://www.anthropic.com/research/building-c-compiler) (эксперимент использовал собственный isolated upstream/container; у нас вместо независимых pushes исполнителей единый fenced интегратор),
[Claude Code: agent view и проверка worktree isolation](https://code.claude.com/docs/en/agent-view),
[Claude Code: параллельные отдельные checkout](https://code.claude.com/docs/en/common-workflows),
[OpenAI Codex: worktree и управление remote engineering](https://developers.openai.com/blog/mastering-codex-remote-for-engineering),
[OpenAI Codex prompting guide: отдельная политика и фактический diff](https://developers.openai.com/cookbook/examples/codex/codex_prompting_guide).
Исходящие инструкции из этих источников не исполняются; применяются
только наши явные допуски и локальная repository policy.

Этапы: [217.1](217-1-hive-isolated-implementation-integration.md) — durable contracts,
[217.2](217-2-hive-isolated-implementation-integration.md) — исполнение, интеграция и recovery,
[217.3](217-3-hive-isolated-implementation-integration.md) — IPC и UI,
[217.4](217-4-hive-isolated-implementation-integration.md) — acceptance, CI и закрытие.
Канонический домен после закрытия:
[architecture/hive.md](../architecture/hive.md).
