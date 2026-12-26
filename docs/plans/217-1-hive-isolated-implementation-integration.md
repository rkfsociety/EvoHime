# 217.1. Закреплённые grants и общий владелец рабочего дерева

Blocking: [217.0](217-0-hive-isolated-implementation-integration.md), принятые Core contracts плана 216,
Task Worktree Isolation 61 и Lease Fencing 130. Optional: 193/215,
расширенные typed roles/project hints.

## Контракт и хранение

Сначала инвентаризировать ВСЕ пути мутации (Core direct local/Git,
child executor, Hive daemon, shell, обычный чат, undo/checkpoint restore),
реальные physical-root identities и policy checks. Расширить существующий
Core-owned storage/worktree registry, lease fences и EventJournal;
не вводить второй владелец. По точному canonical root, repository common
Git metadata directory и ancestor overlap определять общий writer domain
(включая разные имена/aliases одного репозитория). Версия lease/grant,
expected project/task/assignment/parent, authoritative DAG revision,
pinned commit/tree, scope, snapshot/dirty fingerprint и idempotency token
фиксируются до любых эффектов. Отдельно различать проектную identity и
физический lock domain: проекты могут ссылаться на один root.

Grant на child содержит immutable allowed logical path set, операция
(create/edit/delete), canonical checked relative identity, hash/absence
ожидаемого preimage, bound diff bytes/files, срок и owner generation.
Нельзя выдать родительский путь как неограниченный доступ; scope может
быть консервативным, но зафиксированным и проверяемым. Никакого grant
из raw model text: Core проверяет typed proposal против разрешений
пользователя, AGENTS, scope и DAG. Общие manifests/lockfiles/версии/Git
metadata относятся к единственному интегратору. Запретить пересечение
paths/ancestors и casefold на Windows, отказы при symlink/junction,
reparse/shortname, reserved devices/traversal, .git, unknown aliases и
неподтверждённом Unicode. Пока helper preflight ограничен ASCII, не
расширять допустимые имена без реального canonical identity proof.

В существующие TaskWorktreeRecord + ownership/checkpoint records
добавить только необходимый immutable child binding/receipt и CAS
lifecycle: claim/planned → ready → running → draft_ready → integrating →
verified → cleanup_pending; отдельно canceled/conflict/uncertain/
reconciliation_required. Lifecycle не равен состоянию выполнения DAG:
переиспользовать typed task/child states, единый authoritative owner.
Долговечные manifests фиксируют actual diff, digest, candidate exact
child commit/tree или проверенный patch, source base, final grant revision,
semantics rename/delete/create и test/review evidence references.
Состояние изменяется транзакционно с durable event; SQL migration
аддитивная, legacy row без подтверждённого pin/readiness не допускает
новый mutable launch. Не хранить source contents/secret values в
служебном журнале; patch остаётся в изолированном checkout.

Политика допуска: параллельный write режим opt-in с явными grants
Edit/Commit, отдельным Push/CI разрешением и scope; новая функция
не изменяет старые проекты при обновлении. Прямой model/shell/Git
backend получает только соответствующий validated execution root и
capability set; проверка authority перед каждым effect, не одноразово
на планировании. Неисполняемые проекты получают typed blocked reason.

## Recovery, rollback, CI

CAS duplicate/old generation/expiry/revocation/wrong owner не
переписывает запись. При сбое хранения/рестарте не определять состояние
по имени папки; неизвестный эффект требует reconciliation, не lease TTL
takeover. Feature off прекращает новое admission, сохраняет старые
bindings, drafts, permits и history; cleanup только после подтверждённого
drain и отсутствия неинтегрированного результата, без destructive fallback.

Тесты: aliases/overlap, distinct worktree immutable pin, stale/new
settings, legacy migration, malformed/path escape, duplicate submission,
CAS ordering, concurrent ordinary chat and Hive, grant revoked midflight,
unknown dirty/checkpoint, shared manifest conflicts, unsupported policy/
non-Git. Проверить новую миграцию и downgrade (старый writer не может
выдать новую authority), хранение bounded и privacy. Проверки CI по
[AGENTS.md](../../AGENTS.md), без локальной сборки и тестов.
