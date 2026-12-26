# 217.4. Проверка, выпуск и закрытие

Blocking: [217.1](217-1-hive-isolated-implementation-integration.md) →
[217.2](217-2-hive-isolated-implementation-integration.md) →
[217.3](217-3-hive-isolated-implementation-integration.md); accepted DAG216 and existing release gates.
Optional: non-Git/other executor support only as separately verified
future contracts.

## Acceptance

1. На синтетическом тестовом Git проекте с разрешённой изоляцией
   два независимых mutable child фактически перекрываются во времени,
   имеют distinct exact worktree receipts, одинаковую подтверждённую
   base и непересекающиеся grants. Третий dependent ждёт readiness;
   configured per-project cap и фактические backend/resource caps
   соблюдаются, нет искусственных заданий. Read-only поведение не
   деградирует.
2. Обычный чат и Hive на aliases/root или вложенном пути не могут
   обойти одновременного canonical owner. Dirty пользовательский
   checkout до/после имеет тот же HEAD/index/untracked/content
   digest (синтетические контрольные данные); изменения остаются
   в подтверждённых drafts. Запрещённые AGENTS/worktree/shell,
   non-Git, неизвестная identity, dirty/behind/diverged/fetch failure,
   stale grant и out-of-scope writes закрываются с реальной причиной.
3. Exact accepted manifests применяются один раз в стабильном
   порядке; integration tree воспроизводим для одинаковых input
   receipts. Shared file/ancestor/case collisions, changed base,
   invalid hash или unverified paths не резолвятся скрытно. Отдельный
   tester проверяет зависимые изменения; независимый reviewer
   отклоняет intentional defect даже при уверенном отчёте автора.
   Нельзя считать отсутствие отчёта, skip или failed test успехом.
4. Синтетически прервать процесс между durable claim и Git effect,
   между commit и ACK, между push и ACK, до/после CI notification,
   при cancellation/revoke/fencing. После restart фактическая
   identity/ownership/drain разрешает ровно допустимое восстановление;
   no blind retry, no TTL stealing, no duplicate commit/push,
   no destructive cleanup. Неподтверждённый effect виден пользователю.
5. В авторизованном disposable project подтвердить реальный
   non-force push точного integrated SHA один раз, проверку remote,
   exact CI run, release evidence и no-change/no-publish case.
   При недостаточном разрешении остановиться на черновике; при
   failed CI не выдавать verified release и не сбрасывать remote.
   Для EvoHime только разрешённый main и module bump+notes по AGENTS,
   pre-push check, весь blocking CI gate, compatible manifest;
   отдельный проект для живой проверки параллельных writers должен
   разрешать worktrees и согласованную публикацию. Без подтверждения
   реального допуска тест выполняется read-only/draft-only.
6. Windows UI подтверждает проектные статусы и exact run history,
   old snapshot graceful, RU/EN; пользователю не приходится вручную
   разруливать черновики после обычного успешного цикла. Не заявлять
   Android/portable/non-Git support без их собственной приёмки.

## Release evidence и rollback

Unit/property synthetic path/lease/manifest и DAG tests, storage
migration/restart fixture, fake executor/Git adapter fault injection,
локальные bare Git remote только внутри CI, интеграция tool gates и
actual remote verification на разрешённом disposable repo,
UI/IPC projection. All builds/tests exclusively CI по
[AGENTS.md](../../AGENTS.md). Перед выпуском проверить версионные
маршруты affected Core/Hive/contract/UI, bump+notes каждого реально
меняемого публикуемого модуля, свободные tags, полный diff и
блокирующие workflows. Не повышать версию для docs-only плана.

Опубликовать факты: exact commit/versions, project-scope synthetic ID,
distinct assignments, measured overlap vs configured max, diff
digest/result, reviewer/CI/release outcome, отдельные unknown failures.
Не хранить реальные user absolute paths, credentials, исходный
system prompt, raw tools/model logs или приватные содержимые файлов.
Сохранить проверяемые provenance refs и bounded redacted metrics.
Rollback — disable admission новых параллельных writers и integration,
legacy verified single-writer path только если разрешён и нет
conflicted ownership; незавершённые drafts/receipts не теряются.
Не удалять/переписывать remote history, не ослаблять policy gates.

Закрыть лишь после code + integration/recovery + IPC/UI + security
tests и фактической приёмки. Перенести контракт в
[architecture/hive.md](../architecture/hive.md), состояние в
[current-state.md](../current-state.md), evidence в
[release-evidence.md](../release-evidence.md), актуализировать
catalog/roadmap/public records; удалить временные plan files только
после реального закрытия. No unsupported scopes marked complete.
