# 215.1 — Контракт идентичности, provenance и независимых подтверждений

Blocking: [215.0](215-0-hive-verified-project-memory.md), действующие
memory governance/view rights, storage migration ladder, task/worktree
identity, authenticated project binding. Optional: 193.1 — общий session
query/typed guard, 209.1 — закреплённые session identities конкретного
адаптера. Отсутствие нового adapter-specific поля не блокирует
backend-neutral тесты этого этапа.

## Статус текущего узкого среза

В исходном кандидате Core987 существующий урок с непроверенной provenance возвращается без изменения confirmations, created-at, expiry и confidence; первое сохранение остаётся исходным наблюдением сбоя инструмента, не подтверждением восстановления. Обычный чат больше не получает непроверенный обзор Улья по одному пути: legacy API возвращает отсутствие данных без чтения БД, а собственный проверенный механизм Survey Улья не изменяется. Добавлены детерминированные тесты на replay до/после открытия SQLite, другой неподтверждённый task, истечение TTL и отказ от старого обзора. Core987 опубликован; производственный CI подтверждён (52200372860). Независимый проверенный источник, durable fence после forget/eviction, trusted scope identity и проверяемый целевой recall остаются открытыми задачами плана 215.1–215.2.

`ToolMetricRecord` имеет ID строки и task ID, но не подтверждённую связь с независимым receipt/replay; `persist_lesson` в одном из путей вызывается до terminal transition. Поэтому ни новая строка provenance, ни иной task ID сами по себе не доказывают независимость. Ни один действующий writer не передаёт проверенный независимый source link. Критерии принятия ниже остаются незакрытыми.

## Scope и изменяемые контракты

1. Сначала воспроизвести два конкретных статических риска из overview,
   зафиксировать тесты и проверить действующих writers/readers:
   `crates/evohime-core/src/task_memory.rs` (все producers, включая
   `project_scope_id`, `workspace_scope_id`, `task_memory_scope_id`
   и `build_lesson`), `core_agent_memory.rs`,
   `core_journal_memory.rs`, `crates/evohime-local-storage/src/memory_store.rs`,
   `memory_schema.rs`, миграции и `memory_governance.rs`.
   Не предполагать, что все записи одного hash имеют один физический root.
2. Установить единую семантику **trusted project/workspace identity**
   в существующих owners: `project_id` / подтверждённая регистрация
   root (не произвольный model input), execution workspace identity,
   role-independent task/run/assignment scope и read/write view.
   Стабильный project knowledge допускается внутри зарегистрированной
   области независимо от временного имени worktree, но file revision
   и evidence freshness привязаны к фактическому checkout/base.
   Изолированный child не получает права читать произвольный соседний
   checkout, даже если project ID похож или хеш совпал.
   Для обычной папки без Git использовать канонический подтверждённый
   locator и file-hash validation в рамках разрешённой области;
   unknown identity не превращать в общий ключ.
3. Устранить безусловное case folding/backslash normalization из
   authority-решения. Использовать существующие проверенные canonical
   path/identity routines и явный scope binding. Windows alias
   разрешать только при доказанном совпадении области, а не по
   строковой эвристике (в Windows возможна case-sensitive папка).
   Для регистрозависимого FS не склеивать разные `A/a`, буквальный
   backslash/разделитель, разные volume/workspace. Существующие
   legacy hash keys рассматривать как старый формат индексирования,
   не как ACL; scope association подтверждается независимо.
   Additive versioned migration только из фактически доказанных
   соответствий, без bulk-merge, копирования неизвестной private
   памяти или перезаписи чужого scope. Ambiguous/unmapped legacy
   остаётся недоступным для автоматического cross-scope recall;
   пользователь может видеть понятное состояние recovery.
4. Расширить **существующую** запись или typed provenance ref минимально,
   только если недостаёт поля: durable fact reference связывает
   подтверждённую область, source ID/kind/revision, path относительный
   при необходимости, content hash/точную Git basis (если факт из
   committed source), observed-at, authority/confirmation/lifecycle
   и evidence refs. Для пользовательской инструкции источник —
   подтверждённое сообщение/правило и его revision, не выдуманный
   Git commit; для runtime результата — exact task/tool receipt
   или валидируемый artifact. Не хранить копию файла, raw journal,
   prompt, shell command, credentials, скрытые рассуждения или
   приватный абсолютный путь в новых проекциях. Existing
   `MemoryWriteGate`, freshness/expiry и privacy policy обязательны.
   Re-use `memory_store` как authority, `memory_domain` как DTO,
   `ProjectKnowledgeNotebook` как refs, Survey basis как verification;
   не создавать вторую таблицу самих фактов или отдельный memory store.
5. Исправить `upsert_lesson`: existing scope+lesson_key не доказывает
   независимый повтор. Привязать evidence identity к фактическому
   deduplicated source/task/result revision из Core receipt; произвольная
   model-generated строка не подтверждает независимость. Повтор одного
   и того же source, включая restart/replay или дубликат delivery,
   не меняет confirmations, created-at, expiry и confidence.
   Новый independently verified источник может увеличить count ровно
   один раз; применять существующий governance gate и metadata lifecycle.
   Если нет durable unique relation, добавить минимальную bounded
   evidence link/idempotency запись в **существующую** Core SQLite
   (transaction/unique key), не новый DB. В одной транзакции claim
   уникального source link и update/insert урока либо оба, либо ни один.
   Отдельный source revision того же опыта не автоматически новый
   независимый источник; conflicting revision идёт в существующий
   conflict/supersession flow. Migration старых confirmations без
   recoverable evidence не выдумывает источники и не увеличивает count.
   При стирании/архивировании и TTL retain idempotency fence согласно
   existing tombstone/privacy policy, чтобы старый replay не воскресил
   forgotten запись; bounded retention без бессрочного transcript.
   Не расширять намеренно общий generic tool-recovery lesson:
   только обезличенный, подтверждённый совет/класс ошибки может быть
   shared по разрешённому view; project facts, source bodies, raw paths и
   история чата в общий lesson не попадают.
6. Выявить фактических callers старого
   `load_hive_project_survey_summary_from_db`. Если production caller
   отсутствует, исключить возможность будущего bypass (deprecate/remove
   или внутренний verified projection по project identity + basis).
   Если есть — заменить на authoritative bounded path из существующего
   Survey/MemoryView; никогда не передавать path-only stale summary как
   актуальный и не обрезать JSON произвольной строкой. Не делать
   Core dependency от `evohime-hive`: общий типизированный контракт —
   `evohime-hive-contract`, storage owner остаётся прежним.

## Recovery и rollback

Migration additive/re-runnable с existing backup-before-migrate и schema
version; не менять SQLite вручную на установленном ПК. При конфликте
migration/duplicate source/unknown scope вернуть typed reason, сохранить
прошлую authoritative запись, не расширять recall. Interrupted transaction
после restart не может удвоить confirmation. Отозванная permission,
закрытый проект или несовпадающий basis не становятся available от
наличия старого pinned reference. Rollback отключает новые writes/
projection для новых запусков, оставляет additive metadata и историю,
не возвращает к небезопасному cross-scope alias или duplicate
reinforcement; если безопасного старого пути нет — read-only
unavailable.

## Verification

- Детерминированные fixtures: два проекта с одинаковыми именами файлов и
  различной истиной; Linux case-sensitive `A/a` и backslash, Windows
  canonical aliases и case-sensitive exception; re-registration,
  перемещённый checkout, разные remotes/roots, fork/branch и worktree
  от одной project identity с разными базами. Проверить read/write views,
  denied scope, ordinary chat vs agent task, no lookup on unknown alias,
  migration ambiguity, legacy data not lost/not auto merged.
- Тот же exact task/result дважды до и после restart/recovery:
  один source link, прежние confirmations/time/TTL. Разные verified
  задачи с тем же failure class: одна независимая прибавка на каждый
  действительно новый источник. Concurrent duplicates и crash между
  claim/update не дают двойного эффекта. Conflict, expired/archived/
  forgotten source, invalid receipt, redacted/secret/unverified model
  proposal не становится confirmed memory.
- Проверить schema compatibility/read barrier/idempotency, scoped
  retrieval и запрет cross-project/secret. Старый path-only Survey
  loader не может вернуть authoritative fact без matching verified
  basis/revision/identity; сохранённое legacy содержимое остаётся
  справочным только через разрешённый bounded путь.
- CI tests (unit/schema/storage/recovery/security) по
  [AGENTS.md](../../AGENTS.md), без локальной компиляции или тестов.

## Release evidence и критерии выхода

Сохранять contract/schema versions, exact commit SHA, migration fixture
hashes, число unique evidence, confirmations before/after replay,
обезличенные typed scope/denial/recovery outcomes, ссылки CI и rollback
result; не raw source/paths/agent transcripts.

- [ ] Проверено отсутствие cross-project alias/collision и независимого
  memory store, неослабление существующих ACL/permissions.
- [ ] Один source не усиливает факт повторно, concurrent/restart
  recovery доказаны тестом; legacy неизвестная provenance не подделана.
- [ ] Schema и обратимость подтверждены CI; runtime интеграция ещё
  отдельный этап 215.2, новый источник не объявляется работающим UI.

## Следующий узкий срез 28.12.2026 (Core988)

Исходный кандидат Core988/Hive188 закрывает два узких риска. Core связывает подписанную терминальную квитанцию с точным сохранённым намерением и фактическими аргументами вызова; одноимённый пропущенный вызов больше не выбирается по эвристике. При отсутствии доказуемой связи она не создаётся; повтор той же пары идемпотентен, конфликт не переписывает прежнюю связь. Hive передаёт модели карту проекта только после единой проверки актуальной привязки проекта, корня и базы: неизменная проверенная Git-карта допустима, совпадающая карта обычной папки помечена справочной, устаревшие/несовпадающие/legacy Git-карты не передаются. Старые карты сохранены в БД, новых вызовов модели и миграций не добавлено. Фактическое раскрытие ошибочной карты не зафиксировано. CI нового кандидата не выполнялся. Точная атрибуция квитанции ещё не доказывает независимость результата; подтверждённое подкрепление, защита от replay после forget/eviction, полная trusted identity и целевой recall остаются открыты.

Не считаем существующие ранее созданные связи подтверждением независимого результата. Проверки подписи/состояния квитанции и фактических аргументов служат только точной атрибуции; повтор одного результата в новом task или новый UUID сам по себе не доказывает независимость. Критерии принятия 215.1 не закрыты.
