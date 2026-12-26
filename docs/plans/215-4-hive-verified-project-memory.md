# 215.4 — Verification, измерение пользы, release evidence и закрытие

Blocking: принятые [215.1](215-1-hive-verified-project-memory.md),
[215.2](215-2-hive-verified-project-memory.md),
[215.3](215-3-hive-verified-project-memory.md), соответствующие
CI и security/recovery gates, подтверждённая работоспособность
выбранного backend и согласованный read-only тестовый стенд.
Optional: живой повтор на втором поддерживаемом backend и Android
(только при наличии проверенных соответствующих контрактов).
Не считать одну платформу проверкой другой. Не запускать пользовательские
проекты/реальные модульные записи ради измерения без разрешения.

## Acceptance и измеряемый эксперимент

Сначала синтетические unit/schema/storage/security/recovery/IPC
fixtures из 215.1–3. Затем на установленной **проверенной CI**
совместимой версии — заранее определённые тестовые репозитории и
согласованный минимальный read-only прогон реального провайдера/
адаптера с выбранными пользователем model/reasoning/бюджетом/лимитами.
Никаких API keys в отчёте, доплаты, скрытого переключения provider,
tier или автоматического изменения обычных настроек для теста.
Если нет согласованного стенда или разрешённого лимита, отметить
live acceptance pending, не делать вид, что production проверена.

Сравниваем baseline действующего verified build и candidate
на одинаковых целях/fixtures, exact revisions, model/reasoning/
permissions, лимитах и сопоставимом начальном состоянии.
Историю/индексы и cache warmth учитывать отдельно. Если значения
неизвестны/сессии несопоставимы, вывод не делать. Не использовать
реальный пользовательский секрет или содержимое как маркеры;
создать искусственные project facts со стабильными IDs.

1. **Холодная и повторная работа**. Два искусственных проекта
   с одинаковыми именами путей и разными значениями/правилами.
   Построить verified Survey/память одного, затем повторить
   полезную цель на той же revision (новый run и restart).
   Проверить reuse подтверждённой карты/источников, точную
   область, отсутствие повторного full Survey/дублирования
   evidence без причины. Второй проект не получает ни фактов,
   ни истории, ни прав первого. Отдельно ordinary project chat
   и worker memory, общий generic recovery lesson допустим
   только по явной существующей политике.
2. **Targeted recall**. Fixture с большой картой, цель относится
   к последнему модулю. Сравнить source coverage и bytes/tokens
   короткого context packet; критерий 215.2 — нужный модуль/
   группа и доказательства действительно переданы, omitted
   references не выдуманы. Затем два независимых задания
   в одном проекте с разными областями — targeted packets
   без all-to-all history и одинаковых повторных чтений.
3. **Изменение базы**. Проверенный commit A→B с точечным
   изменением файла и связанным правилом/manifest, удаление,
   rename и переключение branch; отдельный dirty worktree
   и новая регистрация/другой project root. Релевантные
   changed facts исключаются до revalidation, unchanged
   подтверждаются hashes; нельзя перенести stale fact на
   новый SHA, выдать partial за complete или пересканировать
   всё без объяснения. На неизменившейся области целевой
   поиск не повторяет полное изучение. Каждое действие
   соответствует current permissions и актуальным правилам.
4. **Restart и replay**. Replay одного exact source/task,
   concurrent duplicate delivery и разные verified источники
   того же lesson; прервать после claim и до перехода
   подтверждения, после сохранения packet, во время refresh.
   Воспроизвести timeout, invalid/stale basis, partial artifact,
   permission revoked, expired/forgotten, unknown effect.
   Confirmations/source counts не растут от replay,
   TTL не продлевается, `unknown` outcome не повторяется.
   UI показывает подтверждённый scope/revision/status, а не
   старый проект. No cross-scope/private/secret leakage.
5. **Proxy для качества решения**. Acceptance проверяется
   фиксированными source ref/ответами из fixture, правильной
   идентичностью и статусом, доказанными путями и выполненными
   критериями. Не использовать субъективное «Ева умнее»,
   количество сгенерированных заметок или количество запущенных
   агентов как качество. Для task с изменениями (только
   отдельный разрешённый временный проект) revalidation и
   current rules перед write, actual tests/commit SHA/release
   evidence по правилам проекта, без обхода песочницы.

## Метрики и критерии принятия

Из existing context/model ledgers и tool metrics собирать по
exact task/run (без raw content):
- фактические input/output/cached tokens (по provider receipts),
  estimated tokens отмечать отдельно; cache ratio только
  при известном знаменателе, unknown ≠ zero;
- model requests/проверенные tool calls, unique source reads,
  repeated reads same revision/range, полные повторные Survey,
  время до результата и пиковое фактическое одновременное
  исполнение при parallel; не считать назначение стартом;
- число реально извлечённых и актуальных required evidence refs,
  omitted/stale/denied/partial reasons, stale facts accepted
  (должно быть 0), cross-scope and secret exposure (0),
  evidence unique/replayed and confirmations delta;
- результат fixed acceptance criteria, outcome verified/partial/
  unavailable, сохранность checkpoint/данных, сведение
  конфликтов и отсутствие duplicate effects.

Сначала абсолютные измерения baseline и candidate, затем
разница при сопоставимости. Для неизменившегося repeat
сценария — строгие критерии: **без нового full Survey**, без
повторной reinforcement одного источника и без потери
required evidence. Targeted fixture должен уменьшить
переданный нерелевантный контекст относительно bounded
order-prefix baseline, сохранив/добавив требуемые refs и
не увеличив число mandatory verification failures. Реальный
token/latency benefit подтверждать только по actual receipts;
если улучшения метрики нет, проверить причину (cold cache,
provider/model changes, недостаточное покрытие и др.),
не заявлять ускорение и не ослаблять проверку ради процентов.
Не обещать произвольный процент экономии заранее; при
сопоставимом ухудшении устранить причину или оставить
направление открытым. Настоящее улучшение — меньшая
повторная работа при не худшем observable результате.

## Release, recovery, rollback и evidence

CI — единственное место сборки и запуска тестов до
публикации ([AGENTS.md](../../AGENTS.md)); локально только
допустимые некомпилирующие проверки. Для changed source
modules поднять версии/заметки строго по AGENTS, docs/tests/
CI-only без bump; gate всех блокирующих workflow по точному SHA,
комплект совместимых опубликованных артефактов и проверка
совместимости до установки. Тестировать живой runtime
только готовыми соответствующими выпусками, не чинить вручную
установленные файлы/SQLite и не публиковать частные исходники.

Evidence: baseline/candidate SHA, module versions, CI links
и фактические test outcomes, обезличенные fixture and contract
digests, matched settings/limitations, counters actual vs
estimated, freshness/identity and replay results, rollback
result. Заполнить `site/development/testing.json` только
подтверждёнными обезличенными показателями, записать
`site/development/records.json` RU/EN реальную готовность
с источником; unknown оставить пустым. Не публиковать
raw prompts, model output, скрытые рассуждения, локальные
пути, credentials, IDs аккаунта/session и private memory.
Если результат нельзя публиковать — приватный отчёт с причиной.

Rollback выключает новые targeted selector/projections для
новых runs через существующий bounded Core control, сохраняет
memory source/revision, confirmation/history, receipts и
Safe lifecycle. Не откатывать security guards до опасного
path alias, replay reinforcement или unverified stale recall.
При невосстановимом scope/identity — unavailable и явная
проверка; не очищать память, не перезапускать внешний эффект.
Доказать rollback на synthetic fixtures без изменения
пользовательской установленной БД.

## Критерии закрытия

- [ ] Все этапы подтверждены CI по точному SHA; scope/freshness,
  partial/unknown, independent evidence и restart invariants
  проходят.
- [ ] Matched read-only живой прогон показывает измеряемое
  уменьшение ненужной работы при сохранении проверенных
  критериев; ограничения приёмки явно записаны.
- [ ] Поддерживаемые IPC/UI проверены, невыполненные платформы/
  adapters не считаются выпущенными; ни одного второго owner.
- [ ] Принятый контракт перенесён в
  [architecture/context-knowledge.md](../architecture/context-knowledge.md)
  и, для фактической интеграции, [architecture/hive.md](../architecture/hive.md);
  обновлены [current-state.md](../current-state.md),
  [release-evidence.md](../release-evidence.md), каталог/roadmap
  и публичные записи. Удалять временные plan-файлы
  только после полного подтверждения, а не после написания
  кода или прохождения одного unit-теста.
