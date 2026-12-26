# 216.1. Типизированный граф и сохранение состояния задач

Blocking: [216.0](216-0-hive-durable-task-graph.md), существующие
TeamCoordinator/TaskOwnership, CAS и immutable run scope.
Optional: 193/208/209/214/215 в пределах уже реализованных контрактов.

## Контракт и storage

Переиспользовать `TeamWorkItem.dependencies`, `required_output_contract`,
`evidence_refs`, `attempt/max_attempts`, `revision`, `WorkItemStatus`
и `TeamCoordinatorPolicy`; не создавать параллельный граф-список
или дублирующий status enum. Уточнить typed semantics и при необходимости
аддитивный versioned DTO в `evohime-hive-contract`, общий для Core/Hive.
Существующий coordinator store остаётся авторитетом задания; граф
восстанавливается из task-scoped work items и immutable run binding.
Не записывать свободный текст модели как binding или подтверждение.

- Stable graph/run/work item ID, parent/project/scope digest, точная
  admitted base (Git revision/worktree receipt или существующая
  non-Git scope revision), goal/required output schema/acceptance refs;
  у каждого item однозначное mandatory prerequisites множество.
- Ownership: тип read/write, нормализованная разрешённая область и
  ссылочный lease/fence generation. Read-only не получает write
  capability; конфликтующая или неизвестная область не запускается
  одновременно. Проверять канонические границы/существующие path gates,
  aliases и непроверяемый symlink/reparse; никакого filesystem доступа
  только по заявлению агента.
- Budget: ссылка на существующий TeamResourceBudget allocation,
  закреплённый backend/model pin, estimate class отдельно от actual
  receipt. Каждый запуск/повтор списывает фактический расход один раз,
  включая отказ/неполные/неизвестные наблюдения по существующей политике.
- Validate scope, отсутствие циклов, self-edge, неизвестных/чужих
  dependencies, duplicate IDs, пустой acceptance, oversized/deep graph.
  Действуют текущие hard bounds coordinator; не расширять caps ради DAG.
  Все необходимые узлы объявляются до ready-волны. Новое discovered
  поручение — ограниченное revision extension под тем же goal/budget и
  после проверки DAG; принятые узлы/порядок/evidence не переписываются.
  Необязательная ветвь не блокирует результат лишь если она явно optional
  в первоначально проверенном acceptance; нельзя сделать обязательный
  критерий необязательным после ошибки.

Запись и переходы — CAS в существующем coordinator store с idempotency
key, точной revision и assignment/lease reference. Сохранить принятую
evidence ссылку, status/review + проверенный digest результата атомарно
до выдачи ready следующего узла. Сам артефакт принадлежит существующему
ArtifactStore/verification owner; checkpoint хранит ссылку и digest,
не отдельные копии логов или сырых ответов. Записать outcome unknown
отдельно от failed при несовпадении receipt; неизвестные токены/цена
null, не 0. Не хранить credentials, hidden reasoning, полный prompt,
сырые tool args или raw app-server payload. Бounded metadata/retention
по существующим владельцам; retention не может удалять единственную
ссылку, необходимую активному незавершённому checkpoint.

## Recovery, rollback, verification

Сделать additive migration с безопасным чтением старых записей:
legacy не объявляется принятым или готовым без восстановленной
точной привязки и evidence; повреждённый/неизвестный scope,
несовпадающая revision/schema и отсутствующий artifact → recovery_required.
Проверить cold restart, повторную доставку события, SQLite rollback,
race двух CAS writers, stale lease, duplicate idempotency key, cycle,
foreign dependency, конфликт scope, optional vs mandatory, disjoint
read readiness; успешный sibling не изменяется после отказа другого.
CI-only, без локальной сборки и тестов. Rollback — отключить новый
admission для новых runs, сохранить checkpoints и неизвестные эффекты,
не удалять/не реконструировать старые состояния. Точные исходные/новые
схемы, migration evidence и ограничения в release evidence.
