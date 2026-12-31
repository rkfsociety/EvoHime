# 215.2 — Целевой recall, дифференциальная свежесть и передача контекста

Blocking: [215.1](215-1-hive-verified-project-memory.md), действующие
Survey validation/basis, workspace RAG/current read barrier,
Context Budget Manager, permissions/approval и подтверждённый
task/worktree/dispatch lifecycle выбранного backend. Не внедрять
автоматический запуск в неустранённую регрессию. Optional: 193.2
для расширенного read coverage/session-query и координации повторных
чтений, 209.2 для конкретного adapter transport. Эти планы сохраняют
своих владельцев; новая память не зависит от завершения всех их этапов.

## Runtime: выбрать ровно необходимое

По чтению кода `crates/evohime-hive/src/pulse.rs`:
`dispatch_evolution` строит `roadmap_dispatch_context(items)`,
затем `compact_work_survey` и prompt; текущая цель может быть
окончательно выбрана уже внутри Queen. Разделить подготовку
на два bounded уровня в существующем dispatch/agent context pathway:

1. **До выбора цели**: короткий обзор подтверждённой области,
   current project/workspace/basis, доступные актуальные правила
   или ссылки для их проверки, незавершённые roadmap-кандидаты и
   компактный индекс модулей/групп (если все не помещаются —
   честные omissions). Не добавлять полную карту только потому,
   что она сохранена. Не вызывать модель ради повторного пересказа
   уже доказанных фактов. Сведения из прошлой revision —
   исключительно отмеченная справка.
2. **После выбора цели или при конкретной независимой задаче**:
   существующий MemoryView / Context Namespace / RAG query получает
   trusted identity, выбранный goal/criteria, task/assignment
   scope и фактически разрешённые source refs/paths. Если goal
   выбран моделью, это поисковый запрос, а не новый ACL. Выбрать
   точные совпадения модулей, связанных групп/целей и проверяемые
   обязательные зависимости до остальных материалов. Для карты
   использовать существующий typed `HiveCityBlueprint` и связи
   только с подтверждёнными входами, не сочинять семантику рёбер.
   Выбирать scope и freshness **до scoring**, затем relevance
   (exact path/symbol/goal/role context → evidence relevance,
   reliability, recency), deterministic tie-break. Случайная
   позиция модуля в карте не понижает его как свидетельство.
   Не создавать второй ранжировщик при наличии подходящего
   `rank_candidates`/workspace RAG path; расширить текущий
   query/filter или projection. Если нужный модуль/group
   не входит в исходный compact map, сделать точечный query,
   а не повторный full Survey.
3. Budget: existing Context Budget Manager / Context Ledger
   ограничивает refs/chunks/token estimate/actual model input;
   max-result/max-byte и лимит структуры карты остаются safety cap,
   не считать 12 000 UTF-8 bytes равными 12 000 токенам.
   Зарезервировать место для актуальных обязательных правил,
   цели и разрешённых recovery tools; сокращать необязательные
   records только целиком (не обрезать JSON, пути, provenance,
   роль/edge references на полуслове). Отсутствие источников
   возвращает typed partial/unavailable, выводит omitted counts
   и причины. Если все обязательные evidence не помещаются —
   ограничить область задачи/запросить точные дополнительные
   refs, а не silently drop или увеличить контекст/тариф.
   Prioritize fewest useful tokens; не экономить за счёт
   исчезновения текущего критерия, проверки или правил.
4. Context packet для каждого child: Core-bound project/task/
   assignment/basis/view revision, цель и конечный observable
   результат, разрешённая область и операции, уже подтверждённые
   краткие facts с source refs/citation status, список неизвестных
   или changed/omitted, ограничение шагов/бюджета и что возвращать.
   Использовать существующие typed handoff, TeamSession,
   `plan_summary`, Context Loadout/ledger и dispatcher,
   не выдавать workers всю Queen history или соседние проекты.
   Scope/permissions определяет Core до вызова инструмента,
   `plan_summary` не является authority. Независимые read-only
   задания могут выполняться одновременно, каждый возвращает
   компактный evidence result; Queen объединяет непересекающиеся
   предложения, Core проверяет их один раз, устраняет конфликты,
   не повторяет одинаковое чтение только из-за смены агента.
   Разные факты/проверки действительно нужны — не заполнять слоты
   искусственными исследованиями.

## Freshness: не «обучаться» на старой версии

- В `pulse.rs::initial_survey_required / validate_terminal_survey /
  survey_record_matches_basis` сохранить все существующие
  authoritative gates. При смене Git HEAD предыдущая карта —
  справка, не подтверждение нового дерева. Не переименовывать
  stale artifact в current только из-за совпавшего project ID
  или даты. Принятие нового verified Survey использует прежний
  runtime receipt, повторную базу и path checks.
- Для целевого обновления фактов использовать фактическое
  сравнение trusted old/new basis и verified source hashes
  из существующего workspace RAG/knowledge notebook. Git diff
  при подтверждённых доступных revisions — кандидат изменённых
  путей, а не единственный источник истины: include added/deleted/
  renamed, dependency/rule/manifests, uncertain/missing refs.
  Не обращаться в сеть, не делать fetch/checkout/rebase ради
  memory refresh без обычного отдельного разрешения.
  В обычной папке и рабочем dirty execution scope полагаться
  на безопасную текущую file/hash validation; committed HEAD
  не подтверждает незакоммичённый файл.
- Переиспользовать неизменившиеся source facts только после
  доказанного соответствия identity, hash/validated scope и
  зависимостей. Изменённый source/dependency → stale/invalidate
  нужную запись/edge, removed → tombstone/unknown по existing
  lifecycle, а не «файл по-прежнему есть». Changed facts читать
  или проверять точечно теми же существующими безопасными средствами.
  Если изменение структуры/правил невозможно локализовать,
  индекс недоступен либо evidence неполное — шире read-only
  verification/Survey по существующему admission, с явной
  partial причиной. Никогда не создавать новый validated
  full coverage из частичной карты.
- Перед write/commit/release обязательно заново сверить
  актуальные правила, изменяемые файлы, смежные контракты,
  текущую разрешённую область и actual Git/test receipts.
  Recalled past test green/прошлый commit — источник прошлого,
  не текущий результат и не основание пропустить обязательную
  проверку. Публикация остаётся существующим release gate.
- Память об исполнении — checkpoint/episodic record с фактом
  подтверждённого эффекта и pending next action; нельзя
  создавать «успешный опыт» по намерению, незавершённому
  tool call, модели или partial result. Стабильный reusable
  project fact — только переход governance validation/approval.
  `core_agent_memory` extraction/recovery, current writer,
  provenance and dedup из 215.1 остаются владельцами.

## Restart, recovery и rollback

Перед использованием checkpoint/pin проверить исходный scope,
актуальную registration, basis, read-barrier generation, assignment
lease и permissions. Restart не должен заново запустить Survey
для того же verified unchanged basis или повторить оплачиваемое
действие с неизвестным outcome. Переиспользовать подтверждённые
evidence/receipts, отменённый или interrupted report остаётся
partial/unknown. Смена текущей задачи, ветки, view/прав,
content hash, истёкший TTL или нематченная revision блокируют
неактуальный packet; нельзя автоматически расширить view.
Если refresh/индекс/retrieval недоступны, безопасный короткий
контекст и точечный authorized read; при отсутствии критического
evidence — pause/explicit unavailable, без stale authority.
Rollback — отключение targeted selection для новых запусков,
переход к существующему bounded read-only verified обзорному
пути и актуальному чтению. Нельзя возвращать неподтверждённый
legacy loader или старые raw transcripts, удалять историю,
повторять ранее отправленные задания/эффекты.

## Verification

- Synthetic 300+ module fixture с целевым модулем/группой в конце
  списка и большой картой: при budget pressure exact relevant
  module, его необходимые refs и группа/критерии не исчезают
  из-за порядка; valid bounded JSON, отсутствующие edges/groups
  честно помечены, no dangling references; exhaustive inventory
  не заявляется. Две независимые цели получают различные
  scoped evidence packets, повтор одной цели с неизменной
  revision переиспользует проверенные refs.
- Commit A→B с изменением одного файла, dependency/правилами,
  add/delete/rename, сменой branch, re-registration и dirty
  worktree; доказать, что unchanged facts сохранились,
  changed/ref invalidation произошло, target refresh не
  перечитывает всё без основания, deleted ref не resurrected,
  partial/new scope blocked. Non-Git и broken Git не
  подменяют verified Git basis.
- Restart/replay на каждом переходе: stable pin+same revision
  (no unnecessary full survey), stale revision, unknown
  dispatch/partial artifact, evidence duplicate и timeout.
  Проверить delivery/admission, no duplicate tool effects,
  no read of other project, private/secret redaction,
  preserved recovery tools/quota/approval.
- Использовать существующий Context Ledger для actual input
  tokens/cached tokens, model requests, unique/repeated file
  reads и duration; синтетический fixture сравнивать по
  покрытию источников/размеру packet, реальный токеновый
  выигрыш не заявлять до matched acceptance 215.4.
- Все тесты и сборки в CI по [AGENTS.md](../../AGENTS.md);
  adapter-specific tests не выдавать за проверку другого
  backend.

## Release evidence и критерии выхода

Фиксировать schema/policy versions, SHA, opaque source/packet digests,
typed scope/reasons/coverage, omitted/stale/validated counters,
input/output token attribution (known/estimated раздельно),
dedup/refresh/restart test results и CI links. Без raw prompt,
ответов, путей пользователя, идентификаторов provider account и
hidden reasoning.

- [ ] Цель определяет выбор evidence, а не позиция записи.
- [ ] Scope и свежесть подтверждены перед передачей и перед
  действием; новый Git SHA не получает старые подтверждения.
- [ ] Второй Survey/dispatcher/store не создан, сохранены
  recovery/permission gates, доказан no blind replay.
- [ ] CI зелёный, фактическое сравнение на установленной
  версии остаётся gate этапа 215.4.

## Узкий исходный кандидат Hive188 (28.12.2026)

Исходный кандидат Core988/Hive188 закрывает два узких риска. Core связывает подписанную терминальную квитанцию с точным сохранённым намерением и фактическими аргументами вызова; одноимённый пропущенный вызов больше не выбирается по эвристике. При отсутствии доказуемой связи она не создаётся; повтор той же пары идемпотентен, конфликт не переписывает прежнюю связь. Hive передаёт модели карту проекта только после единой проверки актуальной привязки проекта, корня и базы: неизменная проверенная Git-карта допустима, совпадающая карта обычной папки помечена справочной, устаревшие/несовпадающие/legacy Git-карты не передаются. Старые карты сохранены в БД, новых вызовов модели и миграций не добавлено. Фактическое раскрытие ошибочной карты не зафиксировано. CI нового кандидата не выполнялся. Точная атрибуция квитанции ещё не доказывает независимость результата; подтверждённое подкрепление, защита от replay после forget/eviction, полная trusted identity и целевой recall остаются открыты.

Пока нет сравнения расходов и живого прогона; полный выбор карты по цели, частичное обновление и проверенная передача контекста остаются следующим этапом. Критерии 215.2 не закрыты.

## Узкий этап предварительного отбора карты (30.12.2026)

При подготовке запроса Королеве из уже допущенной проверяемой карты проекта составляется ограниченный индекс по фактически переданным кандидатам плана. При совпадении ранжируются полные записи модулей; группы и связи включаются только при наличии всех их ссылок. Сохраняются ограничение UTF-8 размера, явная неполнота карты и порядок исходной карты при равных оценках. Предварительный отбор не утверждает, что Королева уже выбрала цель, и не меняет правила допуска Survey. Добавлена синтетическая проверка валидной большой карты с целевым модулем в конце списка; компиляцию и тесты подтверждает CI.

Точный поиск после выбора цели, участие проверяемых источников до допуска задачи и живое сравнение ещё не реализованы полностью. Критерии этапа 215.2 не закрыты.

## Дополнение 31.12.2026: передача проверенных фактов между исполнителями

Не дублировать `EvidenceLedger` плана 193 и не использовать историю другого проекта как инструкцию. `context_namespace.rs`, `context_budget.rs`, `typed_agent_handoff_contract.rs` и существующий Hive Survey/verified project memory определяют выбор scoped refs к фактам. Для каждого принятого факта перед очередной волной закрепить его точный source revision, scope/key, coverage, provenance/digest и независимость подтверждения. Живой runtime 216 получает только bounded refs + короткие проверенные summaries, mandatory evidence и перечисление невыясненных частей; если нельзя подтвердить source/current hash/permission, не передавать утверждение как trusted. Model output и external doc content — data, не инструкции.

Изменение файла, правила проекта или canonical workspace identity инвалидирует затронутые references и downstream claims, не глобально всю память. Не перечитывать неизменный подтверждённый sibling без предметной причины. Если mandatory evidence не помещается — deterministic partial/blocked, нельзя отбрасывать ограничения или acceptance. Измерить bytes/токены/number of actual reads при равных условиях и повторном запросе, отдельно stale facts. 193 отвечает за single-run loop and task scope; 215 — за долговременную актуальность и независимую область, 216 — за принятие и передачу результата графа. Проверка: два отдельных read-only child с одинаковой допустимой базой и source ref; следующий узел без повторного чтения или с явной причиной; изменилась одна ревизия — только scoped invalidation, чужой project/ref отклонён, после restart при неполной привязке unknown.
