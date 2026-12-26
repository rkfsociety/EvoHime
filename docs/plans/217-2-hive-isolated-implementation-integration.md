# 217.2. Изолированное исполнение, единственная интеграция и доставка

Blocking: [217.1](217-1-hive-isolated-implementation-integration.md), подтверждённый DAG 216 и
existing executor/worktree/ownership gates. Optional: 209 для дополнительных
backend modes после их реальной проверки; 215 для project hints.

## Runtime: подготовка и исполнители

1. Queen предлагает ready set. Core повторно проверяет DAG/revision,
   available genuine disjoint write sets, project max/Auto, backend cap,
   team budget, provider admission, permissions и fresh repository policy.
   Зависимые работы ждут, даже если свободны слоты. Уровень проектного
   max — предел, не число обязательных запусков. Не добавлять busywork.
2. Общий владелец repository domain защищает подготовку/publish.
   До Git effects подтвердить exact tracked remote, ref, commit и
   snapshot; no remote/unknown/stale divergent basis получает отдельный
   блокер. Не синхронизировать dirty user checkout и не присоединяться
   к остаточным worktrees. Registry planned claim, bounded creation
   отдельных detached worktree по уникальному exact binding, verify
   ready physical path и Git metadata, затем dispatch. Не создавать
   ветку/ref, запрещённые правилами; не поддержанный проект блокируется.
3. Child tools работают только с выданным write set и собственным
   execution root. Любой raw command/GUI/remote tool, который способен
   писать вне target или создавать commit/push, не допускается, пока
   реальная isolation boundary не подтверждена. Worktree сам не
   обеспечивает этот запрет. Read-only reviewer/test role отдельна.
   Новые файлы в scope проверяются по expected absence; любое
   расширение требует нового grant/admission и пересмотра конфликтов.
4. На завершении child Core/владелец получает actual bounded Git diff,
   проверяет expected base, touched files, hash/absence/rename/delete,
   path identity и grant, фиксирует draft receipt. Не считать текст
   «готово» изменением. Пустой diff = no_change с объяснением, не commit.
   Утерянный или несогласованный результат quarantine/reconciliation.
   Зависимый child получает только доказанную интеграционную revision,
   не конкурентное изменяемое дерево.

## Детерминированная интеграция и проверка

Один уполномоченный интегратор (не свободный shell Королевы) получает
неизменяемый set exact receipts. Повторно применяет
`agent_git_change_sets::isolated_children::preflight`, проверяет полный
DAG/manifest digest, permissions, base remote и user dirty fingerprint.
Детерминированный topological порядок с стабильным task ID tie-break,
никакого порядка по времени ответа модели. Создать отдельный clean
integration checkout штатным registry, применять точные bounded changes
транзакционно к ожидаемому tree. Не перезаписывать живую рабочую папку.
Пересечение, changed base, altered file, неизвестный путь или failed
apply останавливают интеграцию, сохраняют все drafts и конфликтные
квитанции; осмысленное разрешение требует нового plan/grant и повторной
проверки. Не выбирать «ours/theirs» автоматически.

Отдельный tester получает immutable integrated tree, проверяет
совместимость между изменениями и зависимые сценарии. Reviewer вне
авторского child context получает actual diff + evidence и выдаёт typed
accepted/rejected/partial с reason; не должен иметь mutable/publish grant.
Не ослаблять тесты/проверки, чтобы сделать зеленым результат. В
EvoHime сборки/тесты только CI; release candidate следует принятому
проектом порядку, статические проверки и pre-push gate обязательны.
Версии/release notes меняет один интегратор по AGENTS и exact latest
origin/main, не каждый child. Проект, где CI выполняется после push,
отдельно отображает published source, pending CI, verified release или
failure; нельзя требовать CI до push, если workflow фактически
запускается только после него, и нельзя объявлять доставку заранее.

Доверенный release path повторно проверяет immutable manifest/tree,
review/policy, upstream exact target, lease/grant и разрешение Push.
Commit создаётся один раз по idempotency receipt; push только
non-force exact ref, с проверкой compare/base и обязательной проверкой
фактического удалённого SHA; remote changed → conflict. Без отдельных
разрешений не создавать чужие ref/tag, не менять rules/workflows.
CI/release привязываются к exact SHA, не к произвольному зелёному run;
совместимая версия и опубликованные assets проверяются существующим
release path. При CI failure запись source опубликована, release нет;
recovery — bounded corrective work, отдельная проверяемая публикация
по правилам, не reset/rewrite history. Если проект требует ручную
публикацию, сохранить verified draft, не инициировать push.

## Recovery, rollback, verification

Cancel/timeout/lock loss: прекратить admissions, сигнал реальному
executor, дождаться подтверждённого drain; unknown process state
не освобождает ownership и не разрешает следующий writer. Сохранить
durable receipts и drafts; stale generation не может продолжить apply.
Restart/retry считывает exact journal/refs/status: неизвестный commit
проверить по actual tree/parent/hash/receipt; неизвестный push — query
exact remote ref/commit без повторного push; неизвестная CI — проверить
exact run. Если невозможно подтвердить, оставить blocked_uncertain,
никаких blind retries, заставить операцию повторно согласовать scope.
Cleanup только после reconciliation и подтверждённого завершения;
dirty, untracked, ignored user data или orphan commit не удалять.
Rollback — запрет новых writers/интеграции, сохранить артефакты и
историю; обратная поставка только отдельным согласованным non-force
исправлением.

Synthetic CI: два непересекающихся writers на одном commit, DAG
dependency waiting, overlap conflict, out-of-grant changes, stale
base during merge, dirty local checkout intact, ordinary chat overlap,
crash before/after each durable claim, unknown create/commit/push/CI,
stop/revoke/fencing, no double publication, project policy refusal,
non-Git unsupported. Проверить отсутствие hidden shell fallback и
тесты на независимый reviewer, exact integrated tree и failed CI.
