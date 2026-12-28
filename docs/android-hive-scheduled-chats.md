# Android: настоящие чаты запусков расписания Улья

## Контракт

- В настройке каждого расписания два режима: `new_per_run` — новый чат
  для каждого реально заявленного запуска (по умолчанию, включая старые
  расписания при следующем запуске); `shared` — один устойчивый чат
  конкретного расписания после первого запуска. Старые записи запуска без
  чата не превращаются задним числом в придуманные переписки: их прежние
  отчёты доступны по точному ID для диагностики.
- Режим и его epoch — presentation metadata существующего определения,
  не часть immutable JSON/hash, разрешений или preflight fingerprint.
  `set_chat_mode` принимает `id,chat_mode`, сохраняет только будущий
  режим, epoch растёт только при действительном изменении. A→B→A
  не выбирает для текущего режима прежний отдельный запуск.
  `create` принимает то же дополнительное поле, сохранённое до включения
  расписания; остальные параметры прежние.
- Переход actual claim queued→starting→running, immutable linkage
  run/schedule/project/chat/turn/mode+epoch и accepted user message
  в существующем conversation audit journal записываются одним SQLite
  transaction. Legacy отсутствующий режим получает new_per_run и epoch0.
  Стабильные UUID разделены по назначению; проверяются owner/project,
  точное определение и hash, действительная enabled schedule/revision,
  отсутствие чужого existing chat. Ошибка не создаёт чужую/пустую карточку
  и не допускает модель; точный ещё queued run блокируется без orphan starting, если хранилище доступно. Повторный claim не создаёт второй чат/turn.
- Shared хранит историю в одном настоящем чате, но модель по-прежнему
  получает только текущую задачу и проверенный preflight. Нет полного
  растущего префикса, переноса промптов между проектами, изменения
  полномочий, принудительного повторного запуска или нового scheduler.
- `list` возвращает до 200 `scheduled_chats` descriptor rows, следующий
  `scheduled_chats_next` cursor или null. `scheduled_chats` action
  принимает `after` (exclusive UUID chat id); запрос keyset независим
  от latest40 run history. Поля: chat_id, project, title, updated_at_ms,
  latest_turn_id, chat_mode, chat_mode_epoch, running (фактический linked running state).
  latest_turn_id выбирается по времени создания, updated_at — max по всем
  связанным запускам общего чата, включая поздний снимок отменённого. Реальная связь сохраняется
  после удаления отключённого расписания; архивированная карточка GUI
  сохраняет выбранное состояние и собственное имя. У расписания
  `shared_chat_id`, `chat_mode_epoch` + Definition view; у run
  `chat_id`, `chat_turn_id`, frozen `chat_mode`, `chat_mode_epoch`
  + Definition view, null для исторических запусков без чатов.
- Chat row — обычная история Rust `android-local` под точным
  project; query history/export использует реальный принятный turn.
  Managed chat view/export/archive only: ordinary accept/append/dispatch запрещены
  также внутри actual storage transaction; ordinary send/recovery/delete
  запрещены, чтобы не повторить запуск и не уничтожить историю общего
  чата. Это не новое разрешение для внешней публикации.

## Диагностика

Долговечный run остаётся первичным. Terminal projected assistant сообщает
фактический результат, статус, известную причину (включая no_effect),
непрохождение preflight и наблюдённые метрики. Из известного префикса
`Ошибка провайдера: ` извлекаются только фиксированные безопасные коды,
никогда произвольный текст провайдера. Нет выдуманного ответа
модели при недопуске. Numeric/allowlisted activity копируется в
существующий Android activity event; текущая безопасная live-проекция
показывает фактические шаги только для совпавшего active root/run.
Неизвестные секунды/вызовы/usage не превращаются в нулевой расход.
  Omitted учитывает и ранее потерянные события, и дополнительный предел
  проекции; при неизвестном исходном числе указан explicit unknown.
  Открытый активный чат и его экспорт могут включать явно transient live
  snapshot; основной просмотр пока использует обычное окно последних 40
  сообщений, полный сохранённый transcript доступен в существующем export.
Обычный chat export содержит transcript, summary/events JSONL
с `scheduled_run` метриками (не содержит сырых аргументов инструментов,
ключей, скрытых рассуждений). Независимые run receipts остаются
доступны, включая публикацию и CI; chat — не proof успеха.

После сбоя между terminal transition и проекцией недостающая карточка
восстанавливается из уже сохранённого run без нового запроса модели.
Идемпотентная transaction добавляет не более одного assistant результата
и обновление activity. Отмена сохраняет настоящий terminal outcome;
поздний observed worker snapshot на exact cancelled claim принимается
один раз, одинаковый повтор no-op, конфликт отвергается. Он не меняет
run state/timestamp, результат, lease, publication или число attempts,
не заменяет assistant; обновляет только фактическую activity/экспорт.

## Регрессии (detached CI до публикации)

Core portable_background::tests:
- real_scheduled_chat_modes_freeze_epoch_and_keep_exact_project_turns
- scheduled_chat_terminal_projection_recovers_exactly_once_and_keeps_real_reason
- scheduled_chat_collision_never_adopts_an_existing_unmanaged_conversation
- cancelled_real_chat_accepts_one_late_actual_activity_without_new_result_or_attempt
- scheduled_chat_catalog_keyset_reaches_all_real_chats_beyond_recent_runs
- shared_chat_catalog_refreshes_old_late_activity_without_changing_latest_turn
- scheduled_chat_projection_exposes_only_confirmed_publication_and_real_ci
- scheduled_chat_projection_keeps_known_provider_error_and_honest_omission

Native: `managed_scheduled_chat_uses_real_history_and_preserves_failed_export_and_delete_guard`.

Проверить также существующие tests claim/idempotency/restart/uncertain CI,
preflight same-basis and exact publication (mode-only metadata не меняет
hash и допуск), conversation store tests и Android native chat history,
managed send/delete/export tests, Java catalog/pagination/mode epoch.
Публикация и проверка на телефоне остаются отдельными этапами.

## Подтверждённая предрелизная проверка

[CI 52190637904](https://github.com/rkfsociety/EvoHime/actions/runs/52190637904),
job 161389280678, проверен 28.12.2026: все шаги успешны. Исходный detached-кандидат
`2452c1291559aa746bc510c8201ce8716cb8f79d`, форматированное дерево
`0bc86c911dc1417fc18f98aa30ab3b62eb9cb277`, артефакт проверки `18008108093`.
Изолированный CI 52190637904: 91 Core, 537 local storage, 104 native host и 258 JVM — 990 тестов, 0 ошибок и пропусков; 22 обязательные регрессии, arm64/API 29, компиляция настоящего Android UI. Это проверка кандидата Core985/Android243, не подписанный APK, установка или живой запуск.
Сохранность дерева подтверждена: восемь форматированных исходников,
426 допустимых файлов сборки Gradle, неизвестных файлов нет.

Отдельная видимая история запусков заменена переходом из задачи в реальный
чат проекта; диагностика и полный экспорт сохранены. В основном просмотре
доступны последние 40 сообщений; старые запуски без чатов не создают
придуманные переписки.

Живой R74 на Android 241 завершился без эффекта. Core 984 / Android 242
выпущены на `77d07941` независимо, подпись и хеш APK подтверждены;
живой повтор на 242 не подтверждён. Фактическая успешность расписания,
экономия токенов, работа на телефоне и публикация нового кандидата
требуют отдельного подтверждения.

## Производственная проверка и исправление 28.12.2026

Коммит `e560f7000085998972bad9d6df6296e61eec0527`, исходный Core985/Android243.
[Core CI 52192782906](https://github.com/rkfsociety/EvoHime/actions/runs/52192782906),
[job 161396207778](https://github.com/rkfsociety/EvoHime/actions/runs/52192782906/job/161396207778),
Windows `cargo clippy --locked -p evohime-core --all-targets -- -D warnings`.
После изолированных 990 тестов полноценный Core985 CI 52192782906 (job 161396207778) остановился на Windows-проверке Clippy: четыре лишних заимствования в conversation_event_log_store.rs, строки 379, 390, 391, 411. Остальные восемь проверок Core успешны, стабильный релиз пропущен, тег Core985 отсутствует; прежний совместимый набор сохранён.
[Android CI 52192710228](https://github.com/rkfsociety/EvoHime/actions/runs/52192710228):
Android243: workflow 52192710228 (native-tests, build, publish) успешен, тег android-v0.0.243 указывает на e560f7000085998972bad9d6df6296e61eec0527. Независимая сверка хеша APK и живой запуск здесь не подтверждены.
В Core986/Android244 подготовлена точечная правка: удалены четыре лишних знака заимствования без изменения поведения; повторная производственная проверка и публикация ожидаются.
Изолированный CI 52190637904 остаётся успешной, но не равнозначной
полной производственной проверке. Живой R74 Android241 остался без эффекта;
работа на устройстве, экономия токенов и успех реального расписания не доказаны.

### Повторная производственная проверка Core986/Android244

Коммит `b4f5da2ce0ce0563c603c958c52e69cd34bedd7d`.
[Core CI 52195756996](https://github.com/rkfsociety/EvoHime/actions/runs/52195756996),
[job 161405715268](https://github.com/rkfsociety/EvoHime/actions/runs/52195756996/job/161405715268):
`clippy::needless_borrows_for_generic_args` (lib test).
Core986: производственный CI 52195756996, Windows lint job 161405715268, обнаружил пять лишних заимствований в тестовых сценариях portable_background.rs (строки 2473, 3280, 3317, 3383, 3501). Линтер дошёл до тестовой библиотеки; прежние четыре ошибки производственной библиотеки хранения не повторились. Остальные задания ещё выполнялись на момент проверки. Стабильный тег Core986 отсутствовал.
[Android CI 52195687578](https://github.com/rkfsociety/EvoHime/actions/runs/52195687578):
Android244: workflow 52195687578 ещё выполнялся, тег android-v0.0.244 не найден на момент проверки. Нет подтверждения публикации, хеша APK или проверки на устройстве.
Подготовлено тестовое исправление пяти вызовов EventJournal::open без лишнего заимствования, производственный код не меняется. Core986/Android244 сохраняют версии по правилу AGENTS.md №15. Повторный производственный CI ожидается.
Предыдущие 990 предрелизных тестов и результаты Core985/Android243
сохраняются в истории; живой успех и экономия токенов не утверждаются.

### Подтверждённая публикация Core986 и Android244

На коммите `94afc5c824feaf3de8876cd5898677a7a6316ccc` все девять связанных производственных workflow завершились успешно. [Core CI 52197296759](https://github.com/rkfsociety/EvoHime/actions/runs/52197296759): 1469/1469 модульных и 110/110 интеграционных тестов, Windows fmt и Clippy успешны. Подтверждён совместимый комплект 1353 (25 компонентов). [Core986](https://github.com/rkfsociety/EvoHime/releases/tag/module-core-v0.0.000986) опубликован из этого коммита: фактический EXE 74 384 384 байта, SHA-256 `d952fa4b05c0bac332954cb4d0cf62d64beb0dda53477b5caa2ebd4167504f67` совпадает с манифестом.

[Android244](https://github.com/rkfsociety/EvoHime/releases/tag/android-v0.0.244) опубликован из `b4f5da2ce0ce0563c603c958c52e69cd34bedd7d` ([CI 52195687578](https://github.com/rkfsociety/EvoHime/actions/runs/52195687578)); повторный [CI 52197211045](https://github.com/rkfsociety/EvoHime/actions/runs/52197211045) сохранил аттестованный APK с тем же исходным SHA. Фактически скачанные версионный и постоянный APK совпали: 47 746 027 байт, SHA-256 `f460a50ca372dc23206bc0c2b4becc1d4efeaad776c3d438df5d33cf2b12d9b1`. Подпись V2 подтверждена CI. Живая приёмка Android, включая оба режима чата, восстановление после повторного запуска и экспорт, остаётся открытой; экономия токенов не измерялась.
