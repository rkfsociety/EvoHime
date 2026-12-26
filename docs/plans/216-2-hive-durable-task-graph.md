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
