# 216.2. Runtime: готовые ветви, checkpoints и точечное восстановление

Blocking: [216.1](216-1-hive-durable-task-graph.md), действующие 193
guards, 208 observed provider admission, 209 lifecycle и TaskOwnership.
Optional: 214/215. Не менять ownership публикации (217).

## Admission и исполнение

Королева предлагает decomposition и acceptance; deterministic
TeamCoordinator проверяет readiness, ownership, dependencies,
permissions и бюджет. Использовать текущие прямые
`hive_delegate_agent`, `eva_delegate_batch`, `HiveDelivery`,
TeamCoordinationStrategy и существующий typed child executor, не
создавать вторую очередь или автоматическую фоновую генерацию задач.
На первом этапе выбрать один фактически интегрируемый путь; общий
admission требуется до включения второго пути для того же project/run.

Размер волны = минимум числа независимых ready items, свободных
подтверждённых project/process/team/worker слотов, текущего оставшегося
task budget, transport batch cap и реально доступного provider/account
admission. Auto означает адаптацию внутри потолков, а не безграничный
допуск; не вычислять RPM/TPM availability из процента контекста или
теоретической модели. У Codex сохранить наблюдаемый batch cap и
общую квоту аккаунта, у API — существующий Model Gateway/208 scoped
markers. Не повышать budget, не создавать ключи/аккаунты, не подменять
модель или backend. При неизвестных лимитах использовать действующий
консервативный admission; при подтверждённом depletion ждать в
существующем cooldown до допустимого срока либо завершить bounded.
Никакой busy poll, запрос к модели для выяснения времени восстановления
или обход ограничения через новую роль. Когда есть один готовый узел,
исполнять один; когда зависимость открывает новый узел, проверять
реальную готовность заново. Независимые read-only цели отправлять
одной поддерживаемой волной, не serial spawn, если в неё помещаются.
Параллельная запись без подтверждённых ownership/isolation запрещена.

Worker получает только свой bounded assignment, required output,
неизменяемые constraints, проверенные predecessor evidence refs и
бюджет; необязательные справочные сведения не являются фактами.
Возвращает typed outcome, references/digest, доказательства выполненных
критериев, неизвестные/непроверенные части и короткий отчёт. Core
проверяет форму, scope, revision/fence и фактические receipts до
смыслового review Королевы; accepted не выводится из текста, успеха
tool-call или ответа review без необходимых доказательств. При
слишком большом результате получить ограниченные ссылки/страницы
по существующему хранилищу, не молча обрезать обязательный артефакт.
Barrier фиксирует каждый принятый результат отдельно; следующий
зависимый шаг читает только exact accepted revision, а не общее
произвольное сообщение. Детерминированное состояние и сбор итогов
не требуют лишнего модельного вызова.

## Recovery и stop

- Before-send: сохранить assignment/attempt/idempotency/lease; после
  ACK/terminal сохранять фактический receipt. При restart один owner
  восстанавливает состояние из existing coordinator/session/lease,
  проверяет живой Codex turn или подтверждённый результат. Не запускать
  повторный turn с неизвестным outcome. Для любого внешнего эффекта
  руководствоваться существующей idempotency/verification policy.
- Если одна ветвь вернула явный invalid result, классифицировать
  несовпавший acceptance и запросить одну точечную правку того же
  задания в пределах прежней модели/сессии и оставшегося бюджета,
  когда прежняя попытка закрыта/сверена. Не сбрасывать результаты
  siblings и не перепланировать всю задачу. Если ошибка повторилась,
  зависимый узел blocked; эскалация по существующей политике, не
  безусловное увеличение max_attempts. Плановый repeat требует новой
  проверяемой причины/нового scope, не косметического изменения текста.
- Повтор чтения на неизменной базе использовать через существующий
  read-coverage/evidence reuse (193); изменённый base требует
  целевой revalidation именно затронутого evidence, не слепое
  принятие/повтор всей разведки. Durable project memory отдельно (215).
- Отмена пользователя запрещает новые допуски; остановка внешнего
  процесса подтверждается receipt, иначе состояние cancelling /
  recovery_required. Следующий auto-cycle не должен запускаться
  после паузы/stop или когда нужен approval. Удерживать physical
  reservations до завершения/подтверждённой остановки согласно lease.
- No progress, exhausted budget, dependency failure, deadline,
  denied scope, unknown external effect — явные причины терминального
  partial/blocked/stopped. Завершение всей цели только когда все
  обязательные узлы и acceptance gates подтверждены. Неизвестный
  результат не заменяется нулём/успехом.

## Verification и rollback

CI: deterministic fixtures на 4 independent узла и 1 sequential
barrier; волна ограничена 2 slots и transport; quota unknown/429
не делает новый запрос; один invalid sibling восстанавливается, уже
accepted 3 не выполняются снова; duplicate dispatch и stale fence
отклонены; restart до/после ACK, после принятия evidence и до join;
cancel во время ожидания и активной волны; dependency cycle и
overlapping write paths отклонены; no-progress stops без роста бюджета.
Тесты должны проверять реально вызванные tools/turn IDs, а не только
показанный status. CI-only. Rollback выключает новый путь для
новых runs, сохраняет checkpoints/read-only диагностику, требует
сверки старого активного run; не запускает его заново.

## Дополнение 31.12.2026: сквозной admission, квитанции и проверка целей

Источник исходного разрыва на `bfbc5c447`: `crates/evohime-core/src/hive_delegation/direct_admission.rs` process-local с `DirectRunAdmission`, `DirectPermit`, а `crates/evohime-hive-contract/src/team_coordinator.rs` и `crates/evohime-local-storage/src/team_coordinator_store.rs` имеют durable work item и CAS. До внедрения проверить, какие реальные sequential/batch/Codex/Model Gateway пути уже связаны с accepted graph, и не переписывать принятые ветви. Для первого среза под действующей Королевой один реальный путь должен провести предложенное назначение через durable item → резерв → подтверждение dispatch → accepted evidence → unlock B; затем тот же gate для остальных поддерживаемых путей. Прямой вызов child без admission не получает роль готового графового узла молча.

Use существующие `task_checkpoint.rs`, `task_resume.rs`, `task_ownership_lease_fencing.rs`, `child_executor.rs`, `owner_effect_coordinator.rs`, `hive_codex_session.rs`. Перед отправкой сохранить связанный owner/generation, deadline/revision/attempt, idempotency intent/digest, route и budget reference в существующем owner. После подтверждённого эффекта сохранить receipt и фактическую привязку; при неопределённом исходе не повторять ни model turn, ни запись, commit/push. Reconcile точный assignment/receipt, а не просто результат последней сессии. Сохранить accepted siblings при fail/NeedsRevision другой ветви. Разрешение на новый retry существует только в исходном budget/allowed scope и при проверенной безопасной фазе.

У `team_resource_budget.rs` и `team_resource_budget_store.rs` уже есть allocation/usage. Связать их с существующими direct reservations и физическим admission 208 без второго счётчика: ledger фиксирует reserve, admitted, actual provider request/usage, uncertain, terminal release по одному assignment/attempt/request receipt с idempotency и CAS. Отказ до отправки может освободить резерв; неизвестный outcome — retained/unknown, не свободный слот. Повтор/child расходуется из parent budget только один раз. Не повышать RPM/parallelism ради визуальной активности; показывать typed причину минимального ceiling. Показатель actual cost/usage отсутствует — unknown, не zero. Пределы provider/account и observed concurrency не обходятся новой ролью, ключом, моделью или PAID fallback.

`goal.rs`, `core_agent_execution.rs`, `agent_evidence.rs` и TeamCoordinator остаются владельцами verification: связать обязательный критерий цели с accepted item и проверенным evidence; proposal/submission/review/acceptance отдельны. Не подменять incomplete criterion обычным completed после model summary или отсутствия доказательств. При неуспешной проверке — конкретный item NeedsRevision/Blocked с ограниченной попыткой. Для заказа commit/CI/release отдельно подтверждать фактический local tree/remote SHA, CI и release artifact; writer/delivery владелец 217. Каждый accepted predecessor, включая verification receipt, immutable до подтверждённой новой revision.


### Планирование по измеренной полезности

Использовать метрики 193/208, а не равенство RPM и количества агентов: сравнить 1/2/4/8 параллельных независимых заданий при одинаковой приёмке, стабильном префиксе и компактном evidence handoff. Не создавать дополнительные исследования при уже действующем singleflight. Фиксировать принятые результаты, повторное исполнение, waiting/backoff, токены и стоимость только при известном снимке тарифа; не удваивать thinking. Слот выдавать только при наличии полезного готового узла и доступного бюджета. Не запускать автоматический платный fallback.
