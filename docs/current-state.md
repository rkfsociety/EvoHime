# EvoHime — текущее состояние

Обновлено: 2026-12-29.

Этот файл описывает подтверждённое состояние текущего checkout. Исторические
release-gates и результаты отдельных завершённых планов находятся в
[`release-evidence.md`](release-evidence.md); пошаговые незавершённые работы — в
[`plans/README.md`](plans/README.md).

### Eva Device Hub — этап 210.1: локальный реестр устройств (29.12.2026)

Основа плана [210.1](plans/210-1-android-device-hub.md) опубликована в составе совместимого комплекта 1378 из `4b00ba7`. [Android CI](https://github.com/rkfsociety/EvoHime/actions/runs/52569626603) подтверждает сборку и тесты; физическая приёмка pairing, разрешений и команд не завершена.

- Android (0.0.245): раздел «Устройства» позволяет добавлять, просматривать,
  переименовывать, удалять записи и отзывать доступ.
- SQLite: транзакционная миграция v191, отдельные таблицы устройств,
  кандидатов обнаружения, настроек, разрешений и журнала; секреты не сохраняются
  в открытом виде.
- Core: разрешения чтения, изменения, передачи и физического воздействия
  по умолчанию запрещены. Реестр не подтверждает соединение или доверие.
  Подтверждение сопряжения, выдача активных разрешений и выполнение команд
  недоступны до независимой проверки целевого устройства и безопасного
  адаптера. IP-адрес, имя и переданный флаг не дают полномочий.
- Подготовлены тесты реестра, миграции, изоляции и отказа в выполнении команд.

В исходниках `168092a` есть отдельный контракт снимка окна Евы с явным согласием, проверкой безопасного состояния и маскированием защищённых областей. Старые разрешения ограничены карточками оформления; новая возможность требует подтверждения поставки и живой проверки защиты содержимого.

### Автономное исправление задач: ложные отказы, бюджет и диагностика (28.12.2026)

Разбор трейсов установленного клиента (22–28.12) выявил три дефекта,
мешающих Еве самостоятельно исправлять и развивать EvoHime. Исправлены в
`evohime-core` 0.0.000989; локально не собиралось и не тестировалось по
правилам репозитория. CI подтверждён: прогон 52281972910 полностью зелёный,
версия опубликована тегом `module-core-v0.0.000989` (`fcee73358`). Живой
повтор исходных задач на установленной версии ещё не выполнялся.

- Ложный отказ чтения: модель вызывала `read` с выдуманным `root_id` без
  закреплённого набора workspace (задача `6e665fc0`). Раньше это становилось
  `PermissionDenied(FilesystemRead)` → `Denied(Policy)` и останавливало всю
  задачу как repeated failure. Теперь аргументы reference-чтения проверяются
  до авторизации (`reference_read_argument_error`): при отсутствии закреплённого
  набора или невалидных аргументх возвращается восстанавливаемый `InvalidInput`
  с подсказкой повторить чтение без `root_id`. Настоящие проверки авторизации
  (`pinned`-набор, гранты, preflight, revocation) остаются `denied()` без
  изменений; регрессия покрыта тестом
  `hallucinated_root_id_read_is_invalid_input_not_policy_denial`.
- Бюджет до первой правки: guard обязательной мутации считал прогресс только
  правками, поэтому продуктивное исследование без edit убивало задачу на
  6/6 idle-шагов (задача `be1f5b3a`, сабагент `sub-53b4e4aa`). Новый пул
  кредитов `ResearchProgressCredits` (потолок 6 шагов) выдаётся за каждое новое
  подтверждённое evidence (`observation_confirms_progress`) без мутации и
  продлевает только mutation-idle cutoff
  (`terminal_idle_with_research`); абсолютные лимиты итераций, no-progress,
  evidence- и duplicate-гарды не затрагиваются. Повторные чтения известных
  диапазонов кредитов не получают: evidence ledger отсекает дубликаты.
- Продолжение с контрольной точкой: исчерпание бюджета итерации отдельной
  попытки больше не провал всей задачи. Для обычных диспатчей с журналом
  (не Queen, не Hive-маршрут, не цель, не standalone-чат — правило
  `budget_continuation_eligible`) executor передаёт typed-статус
  `budget_exhausted` координатору (`defer_budget_exhausted_completion`), а тот
  принимает ровно одно ограниченное автоматическое продолжение
  (`ensure_task_continuation_run`: policy `task-policy:{task_id}`, run
  `task-run:{task_id}`, `max_continuations=2`, без цели и gates). Prompt
  продолжения (`format_task_continuation_prompt`) несёт контрольную точку и
  сохранённый итог предыдущей попытки (фрагмент ≤1200 символов), чтобы
  исследование и правки не терялись между попытками. Инвариант exactly-once
  терминальной эмиссии сохранён: executor молчит только при handoff,
  координатор эммитит в `(Ok, None)`-ветке для continuation-run или через
  fallback, если принятие не состоялось. Queen/Hive сохраняют собственные
  жизненные циклы, задачи с целью следуют goal-политике.
- Диагностика конфигурации модели: prepare-цепочка `core_agent_context.rs`
  сворачивала внутренние ошибки в generic `ProviderError::Config` без причины
  (queen-задача `eva-pulse-b8468f79` упала после двух делегирований с
  `provider_configuration`, `model=null`, без диагностируемой детали). Теперь
  хелпер `config_error(stage, task_id, error)` пишет точную причину в локальный
  core-лог (`tracing::warn!`) и префиксует сообщение стадией; стабильный код
  `provider_configuration` и классификация `provider_error_reason` сохранены,
  литералы structured-output контрактов не изменены. В model-trace поле
  `config_detail` проходит через тот же редэкшн-канал, что и adapter-диагностика
  (URL/учётные данные не утекают, фрагмент ≤256 символов).

### Дополнение Android от 28.12.2026

Core 984 / Android 242 опубликованы на `77d07941`; подпись и хеш APK
подтверждены, проверка на устройстве ожидается. Кандидат Core985/Android243
прошёл отдельную [предрелизную проверку](android-hive-scheduled-chats.md):
реальные чаты проекта для каждого запуска или один общий чат, переход из
задачи, просмотр последних 40 сообщений и полный экспорт; точная причина
сбоя CI до допуска модели и повторная проверка основания перед публикацией.
990 тестов, 0 ошибок/пропусков, arm64/API 29 и сборка настоящего Android UI.
Это не подтверждение публикации новой версии, установки или живого успеха.
Живой R74 Android241 завершился без эффекта.

Последующая производственная проверка `e560f700`:
После изолированных 990 тестов полноценный Core985 CI 52192782906 (job 161396207778) остановился на Windows-проверке Clippy: четыре лишних заимствования в conversation_event_log_store.rs, строки 379, 390, 391, 411. Остальные восемь проверок Core успешны, стабильный релиз пропущен, тег Core985 отсутствует; прежний совместимый набор сохранён.
Android243: workflow 52192710228 (native-tests, build, publish) успешен, тег android-v0.0.243 указывает на e560f7000085998972bad9d6df6296e61eec0527. Независимая сверка хеша APK и живой запуск здесь не подтверждены.
В Core986/Android244 подготовлена точечная правка: удалены четыре лишних знака заимствования без изменения поведения; повторная производственная проверка и публикация ожидаются.
Core986: производственный CI 52195756996, Windows lint job 161405715268, обнаружил пять лишних заимствований в тестовых сценариях portable_background.rs (строки 2473, 3280, 3317, 3383, 3501). Линтер дошёл до тестовой библиотеки; прежние четыре ошибки производственной библиотеки хранения не повторились. Остальные задания ещё выполнялись на момент проверки. Стабильный тег Core986 отсутствовал.
Android244: workflow 52195687578 ещё выполнялся, тег android-v0.0.244 не найден на момент проверки. Нет подтверждения публикации, хеша APK или проверки на устройстве.
Подготовлено тестовое исправление пяти вызовов EventJournal::open без лишнего заимствования, производственный код не меняется. Core986/Android244 сохраняют версии по правилу AGENTS.md №15. Повторный производственный CI ожидается.
Подробности: [предрелизная и производственная проверки](android-hive-scheduled-chats.md).

Срез 25.12.2026: опубликованы [Core 921](https://github.com/rkfsociety/EvoHime/releases/tag/module-core-v0.0.000921), Hive 166, [UI 510](https://github.com/rkfsociety/EvoHime/releases/tag/module-ui-bundle-v0.0.0510), [updater 173](https://github.com/rkfsociety/EvoHime/releases/tag/module-updater-v0.0.0173), [installer 79](https://github.com/rkfsociety/EvoHime/releases/tag/installer-v0.0.000079), [Android 208](https://github.com/rkfsociety/EvoHime/releases/tag/android-v0.0.208) и совместимый набор 1233.
UI 510 прошёл проверку двух наборов Vitest, IPC, типизации и визуального
стенда на синтетических данных. Установщик 78 прошёл сборку и реальный
сценарий установки/переустановки с повреждённым манифестом в CI.
Скачанные ZIP, EXE и манифесты совпадают с опубликованными SHA-256;
это не подтверждает обновление на пользовательском устройстве.
Точные ссылки и хеши приведены в [`release-evidence.md`](release-evidence.md).
Позднее 25.12 на физическом Windows воспроизведён отказ самозамены updater 171 → 172 и после repair installer 78. Причина — LF в marker с точной Windows-проверкой PID. Updater 173 и installer 79 опубликованы с успешными CI; официальный повтор восстановления на физическом Windows завершился ready, окно/Core/IPC подтверждены, базы сохранены. Следующее самообновление 173 → новая версия ещё не проверено. См. [`update-window-design.md`](update-window-design.md).
UI 509 прошёл все семь связанных CI, 1252 теста; на одном синтетическом
сценарии строгие пересечения изменились с 24 до 23, дополнительный проход
не уменьшил их дальше. APK 207 обновлён и холодный запуск на эмуляторе
подтверждён, но полный цикл Улья и физические длительные прогоны не проверены.
В Core 921 прошёл 1291 unit-тест, в Android 208 — 80 нативных тестов; скачанные
артефакты и совместимый манифест сверены с исходным коммитом.
Ниже приведены также датированные исторические срезы; их ранние ограничения
не отменяют последующих изменений. Актуальные контракты см. в `docs/architecture/`.


## Восстановление прерванных задач

Core сохраняет исходную привязку и сверяет журнал намерений с ревизиями локальных файлов. Автоматическое продолжение доступно для подтверждённых операций над существующими файлами и явно ограниченных задач чтения. Неизвестные внешние эффекты, конфликтующие ревизии и неподтверждённые операции блокируют повтор. Контракты находятся в `task_resume.rs` и `file_effect_recovery.rs`.

## Агентный цикл без прогресса

По итогам разбора трейса Kimi K2.7 Code Cheap Free (15 запросов, 13 вызовов
инструментов, 173 527 токенов и ни одной правки) Core agent loop обновлён:

- ранний адресный поиск (`glob`/`grep`/`read` по точному пути, имени, символу
  или ошибке) вместо последовательного обхода каталогов через `list_dir`;
  последовательные листинги не считаются подтверждённым прогрессом;
- правила проекта из Core-owned snapshot (`AGENTS.md`, `.evohime/rules`)
  загружаются до начала работы, а системная инструкция требует изучить и
  применять их до любого поиска или изменения workspace;
- при отсутствии прогресса или правки Core раньше меняет стратегию: на третьем
  шаге без изменения выдаёт guidance, на четвёртом ограничивает широкий поиск,
  а после шести шагов завершает цикл честным итогом; успешная правка сбрасывает
  эти счётчики;
- инструменты, найденные через `tool_search`, сохраняются на шагах
  восстановления, но финальный зарезервированный ответ всегда tool-free, а само
  обнаружение инструмента не расширяет бюджет без новых данных;
- статистика и интерфейс разделяют успешное выполнение (`success`), частичный
  результат (`partial`) и исчерпанный бюджет (`budget_exhausted`); статус
  сохраняется и в durable истории чата;
- добавлены регрессионные тесты сценария Kimi: unit-тесты прогресса,
  `tool_search`/финализации, категорий статистики и интеграционный прогон с
  последовательными `list_dir`, восстановлением через `tool_search` и
  tool-free финалом. Требуется повторный прогон на установленной версии после CI.

### Дополнение 2026-12-22: Kimi 872

Уточнённые исправления в Core: исходный разрешённый набор схем не
перезаписывается фильтром отдельного шага; discovery не расширяет роль и
не обходится при проверке фактического набора. Вызов недоступного инструмента
получает адресную подсказку tool_search при наличии. Для явной цели
тайм-аут допускает только один повтор с теми же аргументами; повторная
проверка не запускается бесконечно. Обычная многоэтапная работа не требует
постоянной цели. Бюджет, тайм-аут и provider admission не изменены.
Регрессии требуют CI; повторный живой Kimi и ночной Android Hive не проверены.
См. [аудит](audit-kimi-desktop-872-2026-12-22.md).

## Улей (Hive / EvaPulse)

Scoped implementer читает зависимости по точным workspace-relative путям в
пределах существующего read grant; scope ограничивает запись. При устаревшем
RAG-блоке Core один раз пытается сформировать новый отчёт без старого блока,
если есть доступный шаг; иначе выдаёт ограниченный отчёт по выполненным
инструментам, не подтверждая актуальность документов. Неполные результаты
получают terminal_status=partial (либо budget_exhausted), включая передачу
статуса отложенному владельцу события. EvaPulse не считает их успехом.

Оптимизация очереди: для успешных явно закреплённых маршрутов не LiteRouter
Core считает общий интервал 5 секунд между началами сериализованных вызовов,
а не добавляет его после каждого долгого ответа. При ошибках, отмене и
LiteRouter сохраняется post-completion cooldown; provider quota/pacing
не изменены. Введены события release слота и состояния delivery gate.
Для временного проверочного скрипта релизной роли заранее предлагаются
только свободные Git-ignored пути; правила Git и требования проверок
не меняются. Точный снимок ревизии остаётся обязательным.

Новые журналы Core, audit, model trace, Supervisor, Hive daemon и shell
содержат общий случайный `device_id`, а сохранённый Markdown-трейс содержит
ID установки и известную оболочке установленную версию Core на момент экспорта.
ID хранится отдельно от логов и не является credential или hardware fingerprint.
При недоступном или повреждённом файле используется `unknown`.

Версионный RAG source после успешного редактирования файла повторно использует
ранее сохранённый immutable evidence block той же ссылки, пути и хеша;
проверка целостности и отказ для отсутствующего снимка сохраняются.
Ошибка `REQUEST_SOURCE_CHANGED` не маскируется общим кодом Hive.
CI и повтор запуска на установленном клиенте должны подтвердить исправление.

P0 (2026-12-17): Core ставит уведомления визуализации делегирования и файловых операций в ограниченную очередь без ожидания прибытия. Перегрузка или недоступность Hive daemon не блокирует инструменты. Добавлены монотонные длительности дочерних запусков и последовательных tool calls, корреляция родительского и дочернего ID в проекции. CI и повтор замера на установленном приложении остаются обязательными; ускорение пока не измерено.


Улей реализован как Core-owned контур Королевы-маршрутизатора, специализированных child-агентов (`hive_delegate_agent` / `hive_register_role`) и отдельного
системного чата `hive-system-chat`; обычные чаты не попадают в Hive snapshot.
EvaPulse — независимый фоновый daemon: он читает journal observations, соблюдает
бюджет и изолированный каскад `hive` → `hive_fallback` → `Sleep`, а валидированные
сигналы передаёт `HiveSignalReceiver`. API-ключи Улья хранятся shell/main в
зашифрованном `provider.json` через Electron `safeStorage`/Windows DPAPI и
передаются Core только через окружение supervisor. Подробное описание всех
полей `HiveSettings`, proactive evolution, UI и известных ограничений находится
в [`hive-architecture.md`](hive-architecture.md); канонические typed boundaries —
в [`architecture/hive.md`](architecture/hive.md).
В текущей работе добавлены проектные разрешения Улья (чтение, редактирование,
команды/тесты, коммит и push) и передача исходного пути проекта при запуске во
временном worktree. Перед переносом коммита daemon повторно проверяет
разрешение проекта на коммит. При незакоммиченных изменениях в основной
рабочей копии Улей сохраняет отдельный worktree.

Сцена Улья (`HivePulseScene.tsx` в `components/hive/`) — карта выбранного
проекта на 2D Canvas. Проект сопоставляется по пути, для старых снимков без
пути допускается только однозначное совпадение имени. Золотое ядро, агенты
и цветные сотовые районы расположены на кольцах; координаты агентов и их
подписи устойчивы, двигаются только фактические импульсы. Маршрут привязан
к идентификатору поручения, а не только к агенту. В обзоре от шести активных
поручений используются короткие следы; выбранный агент и детальный вид
показывают полный маршрут. Маршруты строятся по препятствиям с ограниченными
повторными проходами; несовместимая трасса не принимается. Не гарантируется
отсутствие всех пересечений. При большом числе модулей используется
адаптивный масштаб и краткие подписи, полные доступны по выбору узла.
Декоративных дорог нет. Данные поступают через `HoneycombWorldState` от
`evohime-hive-daemon`; renderer не владеет состоянием Core. Hive Studio
использует тот же экран на синтетических данных и не входит в production.
Подробный контракт — [архитектура Улья](architecture/hive.md).

## Независимые EvaPulse и Hive (plan 198, закрыт 2026-11-21)

EvaPulse и Hive разделены на уровне Core: `HiveSignalReceiver` принимает только
версионированный bounded signal, проверяет TTL/identity/idempotency и создаёт
Hive-owned task через обычный coordinator path. Acceptance и dead-letter записи
пишутся в bounded journal retention; повторная доставка не создаёт второй task.
Проверка срока действия выполняется в момент приёма, а не по времени создания
сообщения. Lifecycle Pulse отдаётся отдельной `eva_pulse.status` projection и не
входит в сериализуемый Hive snapshot.

Реализация подтверждена CI на `1246e503a477ed4f64563e04061365f5c07b4ff8`:
workflow `module router`, `core module`, `ui-bundle module`, `Rust
documentation` и `compatible release manifest` завершились `success`, Core
опубликован как `module-core-v0.0.000504`, UI bundle — как
`module-ui-bundle-v0.0.0225`. OperationsPanel больше не представляет EvaPulse
как переключатель или режим Улья: состояние Pulse отображается диагностически,
а typing Королевы и ручное обновление snapshot не зависят от Pulse lifecycle.
`core.togglePulse` сохранён как authenticated compatibility/diagnostic command
для старых клиентов. Контракт границы перенесён в
[`architecture/hive.md`](architecture/hive.md), временные plan-файлы удалены.

Headless Linux CLI `eva` автоматически читает настройки провайдера из
`$XDG_CONFIG_HOME/evohime/provider.env` (по умолчанию
`~/.config/evohime/provider.env`) перед запуском Core. Файл и каталог получают
права `0600` и `0700`; явные переменные процесса имеют приоритет.
При интерактивном `eva run` Core-запросы разрешений подтверждаются в терминале;
без TTY ожидание разрешения завершается отказом и кодом 3.

## Внешний вид оболочки

Основная навигация организована как постоянная узкая панель значков, а
контекстная колонка отдельно показывает выбор рабочей папки, создание диалога
и историю чатов. Это отделяет глобальные инструменты от содержимого проекта.
Переключение workspace доступно в левой панели и использует существующие
shell-команды workspace.list/select/pick; composer показывает выбранную
рабочую папку и сохраняет параметры разрешений, провайдера и модели. Сочетания
Ctrl+K (новый чат) и Ctrl+, (настройки) доступны из любой вкладки.
Композер принимает файлы из буфера обмена через Ctrl+V, повторно проверяя, что
они принадлежат выбранному workspace; обычная вставка текста не меняется.

Провайдер и модель для следующей задачи выбираются прямо в композере: список
содержит только рабочие маршруты — провайдеры с сохранённым ключом и
установленный Codex CLI. Провайдер без ключа не показывается вовсе, а если не
настроен ни один, композер предлагает перейти в настройки. Каждый сохранённый
вендор OpenAI-совместимого транспорта показан отдельным пунктом со своими
моделями; каталог моделей, запомненная модель и сама задача используют один и
тот же профиль. Если Core не ответил за 8 секунд или вернул пустой список,
композер показывает причину вместо бесконечной загрузки.

Вспомогательные Workbench/Browser/Trace поверхности не должны сжимать чат до
нечитаемой колонки. Подробная схема, визуальные правила и критерии проверки
описаны в [ui-design.md](ui-design.md). Core ownership, approvals и IPC
семантика не меняются.

Цель выполнения принадлежит конкретному чату: UI показывает её карточку внутри
ленты этого чата (над сообщениями, в прокручиваемой области), всегда раскрытой;
завершённая, отменённая или проваленная цель скрывается автоматически, а пункт
критерия, который агент выполняет сейчас, подсвечивается пульсацией.
`ListGoals` принимает обязательный `chat_id` и Core
фильтрует projection по паре workspace/chat. Общего списка «постоянных целей»
в workspace Overview нет; агентское создание цели без активного чата отклоняется.

Шестерёнка на панели навигации открывает «Внешний вид». Поиск в настройках
находит разделы и параметры оформления. Поиск в колонке проектов фильтрует
папки и названия чатов. На главной странице видны недавние чаты проекта и
счётчик ожидающих разрешений с переходом в Улей, если есть запросы.

«Внешний вид» управляет темой (системная, светлая, тёмная), масштабом,
плотностью, цветом акцента, прозрачностью, свечением и анимацией лотоса.
Можно выбрать фон (PNG, JPEG, WebP до 12 МБ) и сохранить оформление под
своим именем. Локальные темы содержат уменьшенную копию фона, без пути к
файлу. Сброс не удаляет сохранённые темы. При нехватке места интерфейс
предупреждает, что изменения останутся только до закрытия окна. Выбор применяется
сразу и сохраняется в localStorage renderer оболочки; Core и его состояние не
затрагиваются. Там же выбирается язык интерфейса: русский или English. Выбор
сохраняется отдельно от темы и параметров оформления; строки UI и форматирование
дат/чисел обновляются сразу. Сброс оформления сохраняет выбранный язык. Язык
передаётся и системному меню трея.

Отдельное окно обновлений при запуске читает из `window-theme.json` в
каталоге данных EvoHime тему, акцент, язык, прозрачность, свечение и режим
анимации. Оболочка сохраняет только проверенные параметры из дополнительного
аргумента `setTheme`. Фон и коллекция тем остаются в основном окне.
При отсутствии корректных параметров обновление доступно с локальными
настройками окна обновлений или системной темой.

## Интеграции GitHub

Settings «Интеграции» поддерживает сохранение до 50 публичных GitHub
репозиториев в Core SQLite (schema v180). Core обращается к GitHub только по
явному запросу пользователя: показывает сводку и не более 10 открытых issues и
10 pull requests. Используется только анонимный HTTPS GET к `api.github.com`;
redirect отключён, каждый ответ ограничен 512 KiB, общий timeout — 25 секунд.
Вход в аккаунт, приватные репозитории и операции записи не поддерживаются.
Проверки реализации и доставки для этого checkout отмечены в
[`release-evidence.md`](release-evidence.md).

## Универсальные MCP-подключения

Settings → «Интеграции» добавляет удалённые MCP Streamable HTTP серверы по
HTTPS. Core проверяет endpoint существующей SSRF-политикой; query, fragment и
встроенные URL credentials запрещены. Пользователь обновляет `tools/list` и
включает сервер и каждый нужный инструмент отдельно. Настройки и bounded
input schemas хранятся в Core SQLite (schema v185); секреты и bearer-токены не
поддерживаются и не сохраняются.

В обычном чате Core предлагает `mcp_discover` и `mcp_call` для включённых
подключений. `mcp_discover` выдаёт ограниченный каталог и схему аргументов;
`mcp_call` повторно связывает `server_id` и имя инструмента с Core-owned
allowlist, endpoint и permission `McpCall` перед внешним вызовом. Поддержаны
Streamable HTTP protocol `2026-07-28` и legacy initialize lifecycle
`2025-11-25`, `2025-06-18` и `2025-03-26`; SSE-ответы читаются как bounded
JSON-RPC. Инструменты с `x-mcp-header` исключаются, локальные stdio и OAuth
пока недоступны. Описания и схемы серверов считаются недоверенными данными.

## Триггеры событий

Settings → «Триггеры событий» создаёт versioned правила с привязкой к конкретной
версии встроенного workflow. На Windows доступны события завершения/ошибки задач
Core из durable journal и изменения файлов внутри выбранной рабочей папки через
`ReadDirectoryChangesW`. Включённые правила проходят обычную проверку
capability/approval в WorkflowRuntime; история содержит только bounded metadata.
Изменения в рабочей папке пропускаются с outcome `dropped_with_audit`, пока в ней
выполняется workflow, запущенный триггером, чтобы избежать рекурсивного запуска.
Webhook-провайдер не подключён.

`evohime-local-storage` сейчас имеет внутреннюю migration boundary
`src/migrations.rs` с numbered installers для v001–v026, v032–v039,
v042–v116 и v149–v185, а также
bounded-context фасады в `src/domains.rs`. Все исторические installers теперь
вынесены из `lib.rs`; старые store-модули сохраняются только там, где они
ещё являются совместимым публичным контрактом, а новые доменные вызовы
должны проходить через фасады.
В Core внутренние workflow/runtime-модули также закрыты на уровне crate;
проверка ссылок в workspace используется как критерий дальнейшего сужения API.
На текущем этапе `evohime-local-storage` экспортирует 111 публичных модулей
(остальные реализации закрыты на уровне crate), а `evohime-core` — 113;
дальнейшее
сокращение оставшихся модулей требует миграции их фактических потребителей
в доменные фасады.

## Core-owned A2A remote-agent bridge (plan 180 — закрыт 2026-11-27)

Состояние на 2026-12-01: `evohime-core` больше не имеет lib-зависимости от
`evohime-remote`. Контрактные модули `remote_conversation_channels` и
`durable_remote_task_bridge` живут в `evohime-service-contract` (в
`evohime-remote` — реэкспорты), константы `EXTERNAL_AGENT_CONTRACT_ID`/
`EXTERNAL_AGENT_CONTRACT_VERSION`/`A2A_PROTOCOL_VERSION`/`ACP_PROTOCOL_VERSION`
подняты в контрактный крейт. Обработчики `RemoteConversationChannels` и
`DurableRemoteTaskBridge` в координаторе ядра и оба моста внешних агентов
(`dispatch_external_coding_agent_adapter`, `dispatch_agent_client_protocol_bridge`)
делегируют бизнес-логику сервису `remote-a2a` через `ModuleRegistry`
(`remote.channel_op`, `remote.task_bridge_op`, `remote.external_agent_op`,
`remote.acp_bridge_op`) с честным typed Unavailable-фолбэком; ядро сохраняет
за собой envelope-валидацию, supervisor-исполнение (двухфазный
`start_check`/`start_commit`, `cancel_check`/`cancel_commit`) и SQLite-
персистентность returned store-operations. Реестры `external_agents`/
`a2a_runtime` из `IpcBridge` удалены; `evohime-remote` остался в ядре только
как dev-dependency для in-process теста жизненного цикла A2A.

`crates/evohime-remote/src/external_agent_a2a.rs` добавляет bounded Core-owned
contract для outbound A2A remote-agent backend как protocol/backend extension
существующего external-agent owner. Профили, untrusted card snapshots,
delegation requests, context capsules и task bindings детерминированно
валидируются, хэшируются SHA-256 и имеют типизированные переходы состояний.
Card claims не дают локальных capability; сырые карты, заголовки, куки,
транскрипты, токены и сырые цели не сохраняются и не проецируются — только
id, ссылки, хэши и типизированное состояние. Неоднозначная отправка становится
`UnknownOutcome` и не может превратиться в слепой повторный submit.

`crates/evohime-local-storage/src/external_agent_a2a_store.rs` даёт
metadata-only persistence (schema v181) для профилей, хэшей card snapshots и
task bindings; миграция `v181.rs` создаёт `a2a_remote_profiles`,
`a2a_card_snapshots` и `a2a_task_bindings`. `ExternalAgentProtocolKind`
расширен версионированным `A2a` backend kind с проверкой версии протокола в
`validate_preset`. Runtime facade выполняет только outbound profile-owned
discovery/submit/status/cancel с bounded body, redirect-off и post-DNS
SSRF/private-address gate; remote artifacts принимаются только inline после
quota/MIME/hash validation. Authenticated external-agent IPC сохраняет task
bindings в SQLite, предоставляет redacted A2A operations, а при старте Core
переводит nonterminal bindings в `unknown_outcome`/`unavailable` (reconcile-only).
Electron `shell-bridge.ts` и `ExternalCodingAgentAdapterPanel` пробрасывают и
показывают только bounded A2A-метаданные без HTTP/auth в renderer. Inbound
listener, dynamic discovery, credential forwarding и второй
runtime/scheduler/storage authority отсутствуют.

## Image generation and editing

Core exposes typed generate/edit/mask-edit jobs through the existing
ModelGateway and authenticated desktop IPC. Schema v177 stores bounded,
redacted lifecycle metadata only; validated PNG/JPEG outputs are published as
owner-scoped ArtifactStore references after decoded geometry, MIME, signature,
hash and aggregate quota checks. Current providers without an advertised image
output capability return typed unavailable; no live provider generation was
verified. The Operations panel exposes generate/edit when Core advertises the
capability and otherwise shows its unavailable state.

## Актуальный code baseline

Реестр `evohime-tool-runtime` содержит 105 зарегистрированных builtin-id: 99
активных и 6 retired `browser_session_*`, которые остаются только для
типизированного отказа `legacy_disabled` и никогда не попадают в каталог
модели. Каждый манифест теперь отдельно описывает жизненный цикл, маршрут
исполнения (`Registry` или Core-gateway), поддерживаемые ОС, платформенный
backend, внешние программы, headless-ограничения и режим сетевого доступа.
Windows объявлен основной desktop-платформой, Linux — только headless Core CLI,
macOS не заявляется как поддерживаемая платформа. Живая проверка доступности
учитывает `PATH`, наличие Core-gateway, kernel host и настроенных MCP-серверов;
Doctor показывает отдельно зарегистрированные, доступные, ограниченные,
недоступные и retired-инструменты, отсутствующие зависимости и несогласованные
манифесты. Эти предупреждения диагностические и не блокируют работу остальных
инструментов. Заявленный в манифесте лимит результата применяется реестром к
`output` и к сериализованному `structured`, поэтому объявление не расходится с
фактическим поведением.

`bash` (прямой запуск одной программы; `shell` выполняет командную строку
через платформенный shell, `run_script` — файл скрипта; прежние `shell_execute`
и `process_run` удалены) перед созданием процесса проверяет
имя executable и аргументы: известные сетевые клиенты/туннели, домены
`*.trycloudflare.com` и комбинации ссылок на `.env*`, SSH/AWS/Solana credentials,
keystore или сигнатур секретов с upload/POST-признаками отклоняются fail-closed.
Это блокирует известную форму command-based сбора и отправки секретов, но не
является сетевой изоляцией ОС и не гарантирует перехват собственного сетевого
кода произвольного executable; при отсутствии process-level guarantee внешний
dispatch получает typed `unsupported`/`blocked` outcome.

Запуск скриптов выделен в отдельный инструмент `run_script` с правом
`ScriptExecute` (по умолчанию `Ask`): интерпретатор из allow-list
(`powershell`/`python`/`node`) запускает скрипт-файл внутри workspace напрямую,
без оболочки; инлайн-код (`-Command`, `-c`, `-e`) запрещён, вывод и время
ограничены тем же execution profile.

Core-owned sensitive egress boundary завершена в `sensitive_data_guardrails`:
versioned detector pack v1 классифицирует email/credentials/private keys,
phone, Luhn payment cards, IBAN mod-97 и contextual tax IDs без хранения raw
findings. Classification summary поднимает `required_privacy` до route
selection, а exact final payload перед provider/tool/agent effect повторно
проходит destination-aware gate с payload/policy/detector binding. Schema v184
добавляет metadata-only `sensitive_egress_decisions`; OCR/image/audio и remote
sanitizer остаются явно unsupported.

Все 22 workspace packages проходят локальный rustdoc gate для каждого library
target с `-D missing_docs`, `broken_intra_doc_links` и `invalid_html_tags`.
Внешне достижимые Rust API снабжены предметными `///`-описаниями; примеры
исполняются как workspace doc-tests. CI gate определён в
`.github/workflows/rustdoc.yml`; точный post-push результат фиксируется в
`release-evidence.md`.

Текущий опубликованный commit и результаты CI для закрытых направлений
фиксируются в последней записи [`release-evidence.md`](release-evidence.md).
Актуальные release markers берутся из `release-versions/`: `analysis-worker
0.0.000045`, `cli 0.0.000103`, `core 0.0.000504`, `installer 0.0.000066`,
`listener-runtime 0.0.000045`, `listener 0.0.000046`, `shell-host 0.0.000134`,
`supervisor 0.0.000048`, `transaction 0.0.000071`, `ui-bundle 0.0.0225`,
`updater 0.0.000135` и `verifier 0.0.000059`.

Новые задания чата получают из Core conversation log последние 40 durable
реплик пользователя и ассистента (до 64 KiB), сохранённые до текущего запроса.
Они поступают в модель с исходными ролями и учитываются общим context budget;
текущий запрос добавляется после истории. Путь одинаков для model provider и
Codex CLI, а ошибки чтения истории не допускают молчаливого запуска без неё.

Startup `EventJournal::open` выполняет миграции и idempotent schema installers
один раз. Длительные workspace RAG index/search/vector операции используют
bounded pool из подготовленных SQLite connections через `LocalDatabase::open_prepared`;
поисковый запрос больше не устанавливает схему. Pool инвалидируется после
database restore, чтобы следующие операции открыли заменённый файл.

Replay/latest-sequence/review history, conversation history paging и выбранные
Workspace RAG status/provenance reads используют тот же pool
с пределом в четыре prepared connections. Эти read-only операции больше не
держат основную `EventJournal` mutex connection; writes и atomic
read-modify-write остаются на ней и сериализованы. Pool сохраняет restore
generation fence. SQLite schema и IPC не изменялись.

Путь typed execution ledger не выполняет отдельный `BEGIN`/`COMMIT` для каждой
строки: `LocalDatabase::append_ledger_events` валидирует bounded batch, переиспользует
подготовленные SQLite statements и публикует весь batch одной транзакцией. При
ошибке проверки terminal outcome транзакция откатывается целиком; одиночный
`append_ledger_event` остаётся для независимых событий. Startup reconciliation
также использует этот batch-путь. Это устраняет лишние commit-затраты в связанных
операциях ledger, не перенося runtime-состояние из Rust Core.

## Desktop startup performance

Electron validates the supervisor process image asynchronously on the startup
path and preserves the existing authenticated IPC handshake. During the first
60 seconds of a client start, missing or refused pipe connections retry with
a delay capped at 500 ms (existing shorter delays remain unchanged); after
readiness or the startup window, ordinary backoff applies. Authentication,
update gates and post-update health checks retain their existing behavior.

Shell startup logs expose elapsed time for the update gate, supervisor context
and first connected state. Core traces distinguish storage opening, durable
recovery, tool/assets setup, model gateway setup, coordinator setup and bridge
recovery. Best-effort old-log pruning runs on the blocking worker pool after
Core initialization rather than delaying IPC. Mandatory recovery, database
migrations and module integrity checks remain in the critical path. No
startup latency improvement is claimed until Windows measurements exist.
Core now opens the dated structured logger before storage initialization.
`core.startup.begin`, `core.startup.phase` and `core.started` record process
identity and monotonic elapsed milliseconds, including separate database
preparation, settings synchronization, read pool, per-subsystem recovery,
model gateway, coordinator and IPC bridge phases. The observer is optional
for other journal callers. Startup ledger reconciliation skips history when
no dispatch marker is open; otherwise it joins open markers and checks the
latest action state with the existing action/sequence index before preserving
the same reconciliation rules. No schema or recovery contract is changed.
Receipt recovery now logs key lifecycle, schema installation, main-database
integrity check, reconciliation and scheduled key rotation separately. Its
SQLite integrity gate explicitly checks the entire main database instead of
also scanning the attached rebuildable workspace index; main-database
integrity violations still enter read-only recovery. Issue #171: full main
integrity scan uses a bounded temporary pager cache (64 MiB) and restores the
previous cache configuration; the non-ready receipt guard is committed before
the scan, and unexpected recovery errors stop startup. Restart recovery revisits
unknown effects and unfinished recovery ledgers, upgrades blocked decisions
only with durable run-specific evidence, and prevents another run of the same
task from bypassing an unresolved effect. Doctor separates blocked and resumable
runs; terminal effects are not counted as resumable. No automatic replay is
performed. Performance and real-profile recovery require Windows measurements.

Schema 188 retires previously blocked, unleased agent-task effects without
terminal events during upgrade. Their outcome remains unknown, the original recovery evidence is
retained, and an audit event records the retirement. The same task identifier
cannot automatically start another run after retirement. A new task can be
created after inspecting any possible workspace effects. Active leases and
unverified recovery states are left untouched.
Issue #171 follow-up: a failed child result journal write is no longer accepted
as a successful delegation; existing workspace effects must be inspected before
another delegation. Detailed Doctor preserves safe provider failure codes for
catalog requests (not a generation or tool-capability probe). Interrupted
repair diagnosis keeps its recovery marker until evidence is saved, and
duplicate terminal events do not start concurrent evidence inspections.

Updater reads the fixed compatibility release directly, validates the entire
manifest and computes the update plan before requesting module release assets.
A current installation no longer downloads a list of up to 100 releases or
resolves assets for current modules; small updates resolve only the selected
exact tags, and larger plans reuse the release list. Artifact validation and
transaction/rollback semantics are unchanged.

## Durable event delivery

События, которые обязаны попасть в журнал, проходят через bounded ожидающую
`mpsc`-очередь `TaskCoordinator`, а не через lossy `broadcast`. Отдельный
уведомительный `broadcast` получает событие только после journal write, поэтому
`Lagged` у клиента не прерывает запись. Journal SQL, backup и restore выполняются
в blocking worker; ошибка journal или audit удерживается в Core как
`persistence_error` и публикуется событием `EventPersistenceFailed`.
Для событий, связанных с разговором, основной journal, conversation history и
`conversation.event` delivery записываются одним SQLite transaction/commit;
искусственный сбой между вставками проверяется regression-тестом и после
reopen не оставляет частичных строк.

`sequence_id` монотонен, но не непрерывен: retention удаляет истёкшие
`ambient.%` строки и оставляет дырки в нумерации. Оболочка переносит такую
дырку как обычное продвижение курсора и продолжает поток; в `state-gap` она
входит только по типизированному `ReplayGap`, который Core выдаёт тогда, когда
запрошенный курсор старше самого раннего сохранённого события. На gap оболочка
сдвигает курсор на `earliest_available_sequence - 1` и запрашивает
`FullSnapshot`, а серия одинаковых gap-ответов ограничена тремя попытками —
иначе UI навсегда оставался в состоянии «связь с Core потеряна».

`model.context` дополнительно фиксирует bounded lifecycle-поля вызова: номер
итерации, лимит tool-capable итераций, `tool_calls_allowed` и typed
`terminal_reason`. Поэтому trace может отличить обычный вызов с доступными
инструментами от последнего tool-free шага `iteration_limit_final_answer`;
текст итогового сообщения модели не считается доказательством недоступности
инструментов. Старые IPC-клиенты игнорируют эти additive optional fields.

Для сквозного разбора работы агента Core также пишет в тот же durable journal
события `model.trace` с фазами `request` и `response`. В них видны итерация,
модель и маршрут, размеры контекста, число tool schemas/tool calls, фактический
usage, latency и request/response IDs; тело prompt, reasoning и ответа модели
не сохраняются, а для ответа остаётся только content digest. `TracePanel` и
Markdown-экспорт показывают эти события рядом с `model.context`, tool calls,
approval и terminal outcome, поэтому последовательность «контекст → вызов
модели → ответ → инструмент/следующий вызов» восстанавливается по одному
conversation-bound trace.

Conversation-bound `task.failed` trace events передаются в renderer как
redacted terminal projection: в payload остаются только bounded `error_code`,
`source` и `operation` (или безопасная детерминированная классификация), а для
filesystem boundary failures — только безопасные `path_form`, `path_scope` и
`path_boundary_reason` без самого пути.
При malformed или oversized исходном payload сохраняется fallback
`task_failed/core/task.execute`, а не generic или raw payload. Полный error text,
URL, prompt и секреты не сохраняются в этой проекции;
Trace UI показывает диагностические поля отдельно и включает их в Markdown
под заголовком `diagnostics`. Renderer повторно нормализует `task.failed` перед
отображением и экспортом, сохраняя тот же fallback для legacy payload.
Тот же safe projection применяется при записи исходной строки `task.failed` в
глобальный durable event journal, поэтому replay больше не возвращает raw
`error`; fallback transcript и recovery UI показывают только `error_code`.
Обычные conversation-bound trace payloads передаются как projection v3:
тип события, projection kind, фаза, безопасные имена инструментов, bounded
счётчики и размеры payload без самого prompt, arguments, tool output, URL или
секретов. Ошибки filesystem-инструментов дополнительно попадают в bounded
`tool_failures` summary с формой пути, областью и причиной отказа. Поля содержимого остаются redacted; main bridge по-прежнему
отклоняет необработанные URL, prompt и секретные assignment-поля. Экспорт
Markdown дополнительно содержит deterministic summary с диапазоном sequence,
числом событий по типам, outcome задачи, сводкой tool calls и routing statuses.
Для ошибки `ollama.download` trace отдельно показывает, был ли фактически
получен allow-listed marker `shell.ollama_download_fallback`; URL установщика и
raw shell-log payload в renderer не передаются.
При наличии marker он также отображается отдельной карточкой «События
оболочки», чтобы экран и Markdown показывали один и тот же факт.

Экспорт трейса дополнен читаемым транскриптом беседы: `TracePanel` читает
Core-owned журнал conversation через `core.getConversationEvents` (те же
renderer-payload'ы, что показывает чат) и собирает Markdown-раздел `transcript:`
с промптом пользователя, текстом ассистента, вызовами инструментов, их выводом
и терминальной ошибкой; та же секция «Транскрипт беседы» показывается в панели.
`CoreEvent::ToolStarted` и conversation-событие `tool_started` теперь несут
bounded guardrail-redacted `arguments` (≤ 8 KiB, при переполнении суффикс
`…[truncated]`; при блокировке guardrail — `<sensitive_data_blocked>`), поэтому
экспорт объясняет, что именно модель просила сделать. Вывод инструмента для
`CoreEvent::ToolOutput` ограничен 32 KiB с явным суффиксом
`…[tool output truncated; request the rest with a smaller limit or offset]`:
раньше чтение файла около 65 KiB не помещалось в conversation payload и событие
подменялось маркером `conversation.projection_failed`. Исходящий текст
проверяется egress-guardrail чанками по границам строк, поэтому большой tool
output редактируется целиком, а не роняет задачу по размеру. Причина отказа
guardrail остаётся в `task.failed` стабильным кодом (`sensitive_data_blocked`,
`egress_payload_too_large`, `egress_guardrail_unavailable`), а не generic
`task_failed`, и дублируется в model-trace событием `model.egress_blocked` без
тела сообщения. Redacted projection v3
живого потока по-прежнему не несёт prompt, arguments или tool output: транскрипт
строится из журнала conversation, а не перескакивает projection boundary.
Контент транскрипта проходит ту же shell-границу `asTraceContent`, что и раньше:
URL заменяются на `[URL]`, секретные assignment-поля — на `[REDACTED]`.

Отдельная кнопка трейса в верхней панели заменена интерактивным индикатором
«Контекст». Он берёт последнее реальное заполнение окна из событий
`model.context`/`model.trace` и в реальном времени показывает процент и кеш.
По нажатию `TracePanel` открывает аналитику: заполнение контекстного окна,
долю кеш-чтения, распределение оценённых токенов по категориям и источникам,
график динамики вызовов, раскрываемую детализацию категорий, сжатие контекста
и вклад агентов Улья (дочерние задачи `child.workflow`). Raw-трейс и экспорт
`.md`/`.jsonl` перенесены внутрь панели и сохраняют прежние форматы.
`ModelContextProjection` дополнен bounded `categories` (токены и число
элементов по категориям и источникам), а события `usage_snapshot` и
conversation-bound `model.context`/`model.trace`/`child.workflow` передают
безопасные метаданные для аналитики: `cached_input_tokens`, `cache_tokens`,
`iteration`, сжатие/лестницу редукции и роль/состояние дочернего агента без
prompt, arguments и tool output.

Добавлены проверки очереди размера 1 с потоком событий, задержкой чтения и
финальным `task.completed`, а также проверка явного уведомления об ошибке audit.
В Electron bridge крупные поля проверяются отдельным UTF-8 byte-bound helper,
включая Unicode и превышение 512 KiB. В workflow `electron-heavy` real-Core IPC
E2E запускается отдельным обязательным шагом после сборки Core с
`EVOHIME_REQUIRE_REAL_CORE_E2E=1`; локальный режим по-прежнему может пропускать
этот тест без собранного Windows Core.

Исходящая IPC-очередь Core остаётся bounded (`128` кадров), но при заполнении
теперь применяет асинхронный backpressure через `PollSender`, а не закрывает
валидное соединение с ошибкой `outbound IPC frame queue is full`. Регрессионный
тест `channel_writer_waits_for_capacity_instead_of_closing` подтверждает, что
последовательные кадры replay дожидаются чтения writer-задачей.

## Support bundle и добровольный отчёт об ошибке

Electron main формирует `evohime-support-bundle-v2` из разрешённых полей технических метаданных. Неизвестные поля, непрозрачный `payload_json`, тексты/результаты инструментов и произвольные строки логов исключаются; числовые метрики токенов остаются числами. ZIP защищён контрольными суммами. Сохранение локального отчёта доступно без чата; пустые необязательные идентификаторы не являются ошибкой. Публикация отчёта в GitHub выполняется только по явной команде пользователя. Автоматическая отправка при `task.failed` отключена. GitHub issue и unlisted Gist доступны по ссылке, не являются приватным хранилищем. Отчёт не включает переписку и не восстанавливает удалённые чаты.

Electron JSONL diagnostics redacts before enqueue, uses one serialized async
writer per process, and bounds pending records by count and UTF-8 bytes. Main
shell and updater write separate `shell-main.jsonl` / `shell-updater.jsonl`
files so their independent rotation cannot race. Controlled shutdown performs
a bounded flush; a timeout reports only a fixed message to stderr and allows
exit. Support-bundle runtime metadata includes the redacted logger status. The
chat event boundary keeps compact Core instance/epoch/sequence metadata, while
conversation projection helpers own replay deduplication; only the timestamp
LRU is retained locally and it is capped at 256 entries. Workflow event polling
uses `afterSequence`, correlates projections by run ID, drains full pages, and
stops after terminal catch-up. See [`architecture.md`](architecture.md) and [`architecture/workflow.md`](architecture/workflow.md).

## Продуктовая граница

EvoHime — локальное Windows desktop-приложение с одним пользовательским
ярлыком `EvoHime`. Внутри пакета работают Electron shell, updater-модуль с
каталогом `updater\EvoHimeUpdater.exe` и Rust worker `evohime-updater.exe`, `evohime-core.exe` и
`evohime-supervisor.exe`; Core владеет состоянием, SQLite, правами и эффектами,
а renderer получает только проекцию через authenticated versioned named pipe.

В текущий release scope входят Windows 10 2004+ / Windows 11 x64 и один
web-релиз `installer` для первой установки, обновления и восстановления.
Новые версионные релизы, публичный HTTP
server, внешний Node.js runtime, cloud control plane и обязательная GPU-зависимость
не входят в продукт.

## Runtime и упаковка

| Слой | Реализация | Подтверждение |
| --- | --- | --- |
| UI | Electron 45.3.3, React 19.3.1, TypeScript 7.0.2, Vite 8.3.8 | `desktop/evohime-electron/package.json` |
| IPC | `desktop-ipc-v1`, protobuf bindings, HMAC-сессия supervisor | `crates/desktop-ipc/`, `npm run check:protocol` |
| Core | Rust agent runtime, tools, SQLite и provider gateway | `crates/evohime-core/`, `crates/model-gateway/` |
| Supervisor | mutex, Job Object, lifecycle и recovery | `crates/evohime-supervisor/` |
| Native package | Electron shell `EvoHime.exe`, updater-модуль `updater\EvoHimeUpdater.exe` + Rust worker, Core, supervisor, `eva.exe`, analysis worker, listener, transaction и verifier | `scripts/build-windows-native.ps1` |
| Installer | Маленький web `EvoHime-Setup.exe`, который после запуска получает полный комплект модулей | `installer/EvoHime.iss`, `.github/workflows/installer.yml` |

## Headless CLI на Linux

`eva` запускается на Linux и автоматически поднимает соседний `evohime-core`.
Клиент использует существующие Core-команды через owner-only Unix socket и
проверяет UID peer и HMAC session proof. Сборка из checkout:
`cargo build --locked --release -p evohime-cli -p evohime-core`, запуск:
`./target/release/eva doctor --json`. Для выполнения задач настройте провайдера
переменными окружения; Ollama использует `MODEL_PROVIDER=ollama` и
`OLLAMA_MODEL`. Electron shell, Windows supervisor и supervisor-dependent
операции остаются Windows-only.

Для разработки используется PowerShell 7+ и Node.js 22 LTS. В установленный
клиент не вносятся изменения: диагностика и проверки выполняются в исходниках,
временных каталогах или CI.

## Web installer

Упрощённый web-контур: installer source собирается из
опубликованного самодостаточного updater module, проверяется marker- и content-gate
и упаковывается `installer/EvoHime.iss`. Первый запуск открывает
самостоятельный updater, получает fixed `compatibility` manifest и применяет
полный комплект модулей через verified staging/rollback; shell до успешного
apply не запускается. Публикация манифеста останавливается, если последний
релиз updater ниже указанного минимума. Отдельного offline/full installer нет.

Окно updater остаётся видимым во время проверки, скачивания и верификации и
показывает текущий процент. Headless worker запрашивает закрытие окна отдельным
`requires_exit` только непосредственно перед заменой файлов; после self-update
окно запускается повторно, а после общей транзакции запускается Ева.

Версии поставляемых модулей не дублируются отдельной таблицей в статусе: их
канонический источник — файлы `release-versions/*.txt`, перечисленные
выше для текущего baseline.

Plan 174 реализует Core-owned free-access evidence, consent-gated probes,
strict routing и redacted UI projection. Evidence привязано к уникальному
opaque binding сохранённого ключа и текущему profile revision/hash; при
ротации ключа старые rows удаляются до hydration, а ошибка cleanup fail-closes
Core startup. OpenRouter exact-zero pricing plus semantic completion — пока
единственный authority для `VerifiedFreeLimited`. Cloudflare codes 5035/3036
сохраняются только как typed `ActivationRequired`/`QuotaRejected`; успешная
проверка Cloudflare без pricing authority остаётся `Unknown`. `FreeOnly`
останавливает stale/unknown/activation/quota evidence, а `PreferFree` требует
явного paid-fallback option. Реализация, локальные gates и полный GitHub CI
успешны для commit
[`7fa1af30ff2071da390828c1137a7df59308a864`](https://github.com/rkfsociety/EvoHime/commit/7fa1af30ff2071da390828c1137a7df59308a864);
детальные workflow и module release evidence записаны в
[`release-evidence.md`](release-evidence.md).
План 175 реализован и опубликован: затронутые Core и UI bundle module
workflows, module router и Rust documentation gates завершились успешно.
Полный native package acceptance был отменён до завершения после уточнения
модульного scope; его частичный вывод не считается evidence. Точные module tags
и CI evidence приведены в [`release-evidence.md`](release-evidence.md).
SQLite schema v176 добавляет metadata-only extraction source, provenance links,
fenced lease и candidate freshness/head CAS поверх неизменённой v175 истории.
Core durable-записывает eligible source до `TaskCompleted`, сохраняет typed
origin/root/depth, сериализует dialog/ambient извлечение cancellation-safe
RAII lease и восстанавливает bounded source через существующую background
reconciliation точку. Auxiliary extractor dispatch требует durable Model
Request Provenance v1 envelope, receipt и dispatch marker; failure блокирует
provider вызов и записывается как typed lifecycle outcome. Event
`memory.extraction` и read-only `OperationsPanel` показывают только bounded
metadata. Основное тело памяти остаётся в единственном Memory storage owner.
Затронутые module markers повышены только для `core` и `ui-bundle`; подтверждение
их публикации и полных GitHub gates будет добавлено в
[`release-evidence.md`](release-evidence.md).
План 173 Cloud Provider Profiles закрыт: явная profile identity и отдельный
Cloudflare account ID проходят через encrypted provider store и supervisor
environment; Core хранит bounded profile/catalog snapshots в SQLite schema
v174, выполняет discovery и capability preflight, а при старте восстанавливает
только валидированные snapshots. Каталог имеет lifecycle
`Fresh/Stale/Unavailable/CredentialRejected/DiscoveryUnsupported`, typed
failure codes и deterministic deduplication; provider errors не раскрываются в
projection. Stale/expired/failed snapshots и подтверждённое отсутствие модели
не проходят route preflight; `DiscoveryUnsupported` не блокирует явно
выбранный model ID. Только подтверждённое `Unsupported` для chat или
запрошенных tool calls блокирует dispatch. Неизвестные capability и исходное
provider health остаются `Unknown`. Bounded redacted `provider_catalog`
передаётся через существующий authenticated `model.catalog`; ProviderForm и
ModelPicker отображают Core-owned profile, lifecycle и capability state.
Полный контракт находится в [`architecture/model-routing.md`](architecture/model-routing.md), проверки —
в [`release-evidence.md`](release-evidence.md).
Каталог моделей провайдера принимается в пределах 16 MiB и 4096 записей: этот
предел вмещает реальные ответы OpenAI-совместимых агрегаторов (LiteRouter
отдаёт около 4,2 MiB и 1743 модели).
Сжатый контекст — это представление одного вызова модели, а не замена истории
задачи: `messages` сохраняют полный диалог, а `context_ledger` фиксирует
выборку. Вытесненные в artifact store элементы несут bounded summary в prompt,
а выбранные записи scratchpad (facts, tool findings) попадают в контекст явно,
поэтому модель видит результаты инструментов и после сокращения контекста.
Выбранная модель сохраняется в `shell/provider.json` и при следующем запуске
передаётся Core как модель маршрута; ModelPicker не подменяет её первым
элементом каталога. Windows named-pipe сервер обслуживает shell и CLI
одновременно, поэтому `eva` работает и при запущенном desktop-приложении.
Ошибка каталога при выборе модели больше не закрывает IPC-соединение: Core
отвечает типизированным `model.select.rejected` с безопасным кодом причины, а
ModelPicker показывает отказ и не повторяет автоматический выбор модели.
Новое состояние трассы выпускается как `routing.trace` schema v2; renderer
сохраняет чтение ранее сохранённых v1 событий.
Staging marker updater теперь всегда записывается как полный
`evohime.component-manifest.v1`, совместимый со встроенным transaction parser.
При staged apply активный `evohime-updater.exe` исключается из preflight и
backup/copy: его замена выполняется отдельной операцией после выхода worker.
Обработчик сообщений renderer использует новый объектный API Electron для
`console-message`, поэтому updater больше не должен печатать предупреждение о
deprecated positional arguments в консольное окно.
При post-update запуске supervisor получает внутренний признак живой
транзакции и откладывает recovery до health-handshake/commit, чтобы не
откатывать установку параллельно с transaction worker.

## Граница текущего checkout и CI

Текущий checkout содержит task-only реализацию единственного web-установщика и
self-contained updater в `main`. `HEAD` `376fa354` совпадает с
`origin/main`; последний коммит, меняющий код, — `cbd5aa6539ff873248a418ceb133e61fcb91417d`.
Module router и Core workflow для этого code baseline завершились успешно;
подробное redacted evidence находится в
[`release-evidence.md`](release-evidence.md).

## История чата в renderer

`conversation-projection` хранит загруженные history pages отдельно от
текущих `subscribed`/`live` событий и сохраняет монотонный cursor подписки.
Новые события не удаляют ранее загруженную историю. `TaskTimeline` принимает
только новый префикс/суффикс общего event-потока, индексирует страницы и
conversation event IDs, и обновляет только затронутую проекцию; подписка
пересоздаётся отдельно при смене чата или восстановлении соединения и хранится
в Core на уровне конкретного IPC-соединения, а не в общем состоянии процесса. Он
отображает историю через перемещаемое окно до 80 строк, сохраняет позицию чтения при prepend
старой страницы и не автопрокручивает пользователя, если он читает старый
участок ленты.

Список чатов оболочки показывается деревом в левой панели: каждый проект
раскрывается и содержит свои чаты (`chat.listAll` возвращает все чаты, сайдбар
группирует их по `workspacePath`), чаты без проекта собраны в отдельную группу.
Модельная история привязана к ID conversation, а проектный контекст — к
workspace scope. Открытие чата из дерева переключает оболочку на его проект,
поэтому новый запрос создаёт или открывает только чат выбранного проекта.

Исторические refs и workflow закрытых планов сохранены в
[`release-evidence.md`](release-evidence.md) с их исходными commit и run ID.

Постоянные каналы поставки разделены по назначению: [`Latest`](https://github.com/rkfsociety/EvoHime/releases/latest) — актуальный версионный web installer (`installer` — совместимая копия), [`listener`](https://github.com/rkfsociety/EvoHime/releases/tag/listener) — отдельный модульный release listener runtime.
Локально по умолчанию выполняются быстрые проверки; полный acceptance-прогон
Rust, Electron, native package и installer является обязательным в GitHub
Actions и может запускаться локально при необходимости.

Core pipe работает fail-closed: отсутствие authenticated context вне явного
`EVOHIME_DEV_MODE=1` останавливает процесс до открытия базы и pipe. Негативные
запуски реального Core проверяет `crates/evohime-core/tests/production_pipe_startup.rs`;
политику dev-режима и сохранение authentication — тесты `pipe_server`.

## Пользовательская оболочка

Основная навигация находится в одном окне Electron. Слева доступны workspace и
чаты, а также быстрые действия `Новый чат`, `Запланировано` и `Плагины`.
Пользовательские представления:

- `Обзор` — состояние системы и workspace;
- `Состояние Евы` — важные предупреждения, запросы пользователя и память; технические показатели, журналы и обслуживание перенесены в настройки → расширенные настройки → диагностика;
- `Улей` — единый дашборд: департаменты, Королева Ева, метрики и бюджет,
  активные агенты, логи и решения human-in-the-loop; мини-чат, индикатор
  «Королева печатает», approvals и статусы задач читаются из typed event log
  `hive-system-chat`, live-подписка принадлежит своему IPC-соединению, а
  маршрут `hive` на IPC-границе назначается только shell-клиенту Electron с
  этим `conversation_id`;
- `Продолжения`, `Анализ`, `Слух`;
- `Запланировано` — список локальных automation schedules.

Отдельных UI-разделов «Ревью планов» и «Составные задачи» нет. Ревью можно запросить в обычном чате с Markdown-вложением или файлом проекта; прежний журнал ревью и Core-контракты сохраняются без изменений. В обычном чате Core агенту
доступны фиксированный каталог workflow и инструменты запуска, статуса и отмены;
произвольного редактирования графов нет. `child`-узлы исполняет Core-owned
исполнитель зарегистрированных ролей: read-only инструменты, grants как
подмножество родителя, бюджет как остаток родителя и pinned TeamSession при её
наличии. Отчёт проходит `Validating → WaitingParentAcceptance → Accepted` и
возвращается в fan-in. Панель «Дочерние задачи и контексты» показывает bounded
timeline `child.workflow` со статусом роли и кратким отчётом, без prompt и сырого
вывода инструментов. Run status и cancel доступны только из workspace, в котором
запуск был создан. Глубина child nesting ограничена `MAX_CHILD_DEPTH = 2`:
королева → рабочий (`depth=1`) и подагенты рабочего (`depth=2`). Подагент
уровня 2 не может порождать детей (`child_depth_exceeded`), глубина 3 и больше
запрещена. Дополнительный hop разрешён только queen-issued `DelegationGrant`;
без grant попытка отклоняется как `delegation_not_granted`, grants подагента
обязаны быть подмножеством grants рабочего, а бюджет — долей остатка бюджета
рабочего. `DelegationGrant.max_children` — потолок, а не план: рабочий порождает
подагентов лениво, по одному, ждёт отчёт и останавливается досрочно при
решённой задаче, возвращая неиспользованное время; одновременно в работе не
больше `max_parallel_subagents`. Потолок выбирает королева (явно или
эвристикой `HiveSettings::choose_delegation_ceiling`), а расширить его может
только queen-side `extend_delegation` по запросу рабочего и в пределах
`HiveSettings` (16/0/64 по умолчанию; ноль для параллельности включает автоматический выбор Королевы по независимым частям задачи и RPM активного провайдера, а положительное значение задаёт пользовательский максимум. Workflow-wide guard остаётся положительным).
`parent_is_child` проверяется не только как поле запроса: executor
устанавливает runtime-маркер `ChildExecutionContext` с глубиной вокруг
воркера, поэтому claim без маркера отклоняется как `child_context_missing`, а
`depth` нельзя подделать из IPC или legacy-команды. `NestedChildForbidden`
сохраняется для недопустимой вложенности и legacy-пути без grant.
`OperationsPanel` показывает `depth=1`/`depth=2`, отдельный статус подагента и
ленивый fan-out (`подагенты N / M`, ожидания, «в работе», «ожидает решения»,
«расширение grant'а запрошено») в существующем child timeline, без нового
agent loop или панели.
Executor и legacy `SubmitChildRequest`/`SubmitChildReport` используют один
`child_workflow` writer для checkpoint, projection, accepted report и handoff —
одинаковый отчёт даёт одинаковые структуры независимо от пути. TeamSession
читается не более 64 записей по 64 KiB (snapshot сверх лимита не сохраняется), а
projection несёт `report_status` из enum и `report_summary` не длиннее 512
символов.

Инструмент `run_agent` выполняет настоящий вложенный agent loop, а не
заглушку: Core перехватывает вызов до реестра и запускает bounded read-only
субагента с собственным task id. Субагент видит только `list_dir`/`glob`/`read`/
`grep`/`file_stat`, `git status/diff/log/show/blame/changed_files` и `memory_search`;
его отдельная permission-сессия запрещает запись, shell, git write, браузер,
MCP и микрофон, а workflow, `run_agent`, app и kernel-инструменты не попадают в
каталог. `max_steps` выбирает основной агент (по умолчанию 8); жёсткого верхнего
потолка нет, и делегированный агент всегда останавливается на своём конечном
бюджете, даже если тот больше стандартных 32 шагов. `timeout_ms` — не больше
180 секунд, `model_route` закрепляет модель, а provider/profile наследуются от
родителя. Глубина вложенности — один уровень: субагент не может запустить ещё
одного (`run_agent cannot start a nested subagent`). События и tool chatter
субагента дренируются и не попадают ни в conversation log, ни в дашборд Улья;
наружу возвращается только итоговый ответ и bounded метаданные.

`OperationsPanel` получил отдельную секцию «Состояние улья», которая раз в 2
секунды запрашивает read-only команду `core.getHiveState` и отображает
`HiveStateSnapshot` (`crates/evohime-hive/src/state.rs`): королеву, число
агентов и активных задач, сетку департаментов `active_count / max_capacity` с
полосками прогресса, список активных агентов с ролью, текущим действием,
глубиной и прогрессом подагентов, а также поток задач Processing / Analyzing /
Plan. Snapshot собирается из bounded-окна `child.workflow` в журнале, активных
записей `persistent_agent_registry` и `HiveSettings`; в окно входят только
поддеревья, чей корень привязан к `hive-system-chat` (шаблоны обычных чатов в
дашборд не попадают). Это производная проекция
без prompt, отчётов и вывода инструментов. Пустой журнал или реестр дают пустые
массивы и нулевые метрики, а не ошибку. Секция бюджета показывает выбранный
профиль и модель, committed dispatch-счётчики за скользящие минуту/час/сутки
против RPM/RPH/RPD из route configuration (нулевой cap — «лимит не настроен»),
настроенную дневную квоту токенов с окном «сутки UTC» или «скользящие 24 часа»
и дневную оценку стоимости DeepSeek по фактическому usage из
`context_ledger_usage`, включая provider-reported cache-hit tokens и
peak/off-peak тариф по времени отправки запроса. Квота считается по usage,
записанному со scope маршрута (`hive` или `hive_fallback`), поэтому основной и
резервный маршруты и общие чаты не делят один счётчик. Недоступная история
отдаётся как `budget.history_available = false`, неизвестная модель или
отсутствующий тариф — как недоступная стоимость, а не как нулевой расход.

`EvaPulse` — фоновый цикл улья (демон `evohime-hive-daemon`,
`crates/evohime-hive/src/pulse.rs`). Он стартует supervisor'ом вместе с Core.
Level 1 наблюдения работает по `HiveSettings.local_observation_interval_secs`
(по умолчанию 60 с) и не вызывает модель; Level 2 принятия решений ограничен
`HiveSettings.llm_dispatch_interval_secs` (по умолчанию 1800 с). Перед каждым
циклом демон читает committed dispatch-окна, дневную оценку DeepSeek и
bounded-окно `child.workflow`; при исчерпанном бюджете
(`daily_budget_usd = 0` или оценка расхода достигла потолка), окне LiteRouter,
исчерпанной дневной квоте токенов маршрута Улья или серверной квоте LiteRouter
он засыпает до точного `wake_at_ms` (самого позднего из известных сроков), не
создавая задач. Серверное состояние квот берётся тем же read-only клиентом
аккаунта с кэшем не чаще раза в минуту; неизвестный срок не превращается в
ложное ожидание. Новые упавшие воркеры
приводят к одному bounded `EvaPulseSignal`, по которому `HiveSignalReceiver`
создаёт одну ограниченную recovery-задачу Улья, но только
на primary-маршруте LiteRouter: DeepSeek и другие маршруты для фоновой работы не
используются, а 429 не повторяется и не уходит в платный fallback. Для проекта
с включённым допуском `allow_self_tools` recovery-задача получает инструкции
автономного ремонта и capability `eva_self_development` с каталогом
`eva_workspace_*`; Core проверяет допуски проекта и сохраняет штатные
permission approvals и тестовый gate перед commit/push. Без допуска остаётся
read-only исследование.

Перед первой автономной работой Королева выполняет read-only `Survey` и утверждает
blueprint архитектора. В схеме 2 архитектор сам выбирает модули, визуальные районы
и их оттенки, связи и рабочие группы с ролями, целями, обслуживаемыми путями и
вместимостью. Renderer группирует модули по выбранным районам без фиксированного
каталога типов. Bounded-сканер проверяет выбранные пути и собирает статистику.
Survey сохраняется только после проверки полного города; без корректного
blueprint город остаётся пустым и автономная работа не стартует. Отчёт хранится в
`hive_project_surveys` (`hive.db`, schema v5) вместе с отпечатком checkout
(HEAD + porcelain + numstat). Пока отпечаток не изменился, перезапуск демона
переиспользует отчёт; при изменении проекта выполняется обновление с предыдущим
отчётом. Автономная задача использует `role_id`, `objective` и `module_paths`
групп из blueprint и регистрирует выбранную роль через `hive_register_role`, если
она ещё недоступна.
Перед стартом каждой задачи в Git-проекте демон требует чистое дерево и
настроенный upstream, обновляет remote-ссылки, сравнивает всю историю и
fast-forward-ит только отстающую ветку. Локальные неопубликованные commits,
расхождение истории, незавершённая Git-операция и недоступный remote блокируют
задачу. Перед commit/push оркестратор должен заново прочитать действующие правила
проекта; правила о PR и подтверждении пользователя сохраняют приоритет.
Self-development checkout задаётся в дашборде Улья кнопкой «Добавить как проект
с Self-Tools»: UI проверяет путь через `EvaWorkspace::open` и регистрирует его
проектом с `allow_self_tools`; отдельного поля настройки с сохранением и
ошибкой «саморазвитие отключено» больше нет. Gateway
записывает полученный cooldown в process-local `rate_limit_signal`, и демон
читает его перед следующим циклом. Здоровый цикл
пишет `EvaPulse: all good` в `core.jsonl`. Ручное управление остаётся
`core.togglePulse` (proto command 287): `false` переводит демон в `disabled`,
`true` будит его и запускает цикл сразу; панель Улья этот вызов не использует.
Статус Pulse отдаётся отдельной проекцией `eva_pulse.status` (proto command
292), а `hive_state.snapshot` schema v7 несёт только Hive-owned состояние и
читает старые schema 1–6 через совместимый fallback. Снимок также содержит
настроенные лимиты запросов и дневную квоту токенов (с окном сброса) для
основного и резервного маршрутов Улья, фактический `daily_budget_usd`, число
начатых задач за UTC-сутки и среднюю длительность завершённых задач из Core
event journal; при ошибке чтения UI показывает нули. Мок-метрики, лимит `$0.50`
и демо-логи удалены.

Специальная настройка `HiveSettings.eva_workspace_path` («исходники Евы»)
удалена насквозь: поля в контракте, IPC-команд и UI для неё больше нет, Улью
без разницы, что за проект — любой зарегистрированный проект изучается и
улучшается одинаково, саморазвитие включается допуском `allow_self_tools`
конкретного проекта. Legacy-ключ из старых настроек при первом чтении
мигрирует в обычный проект (с `allow_self_tools`) и из файла настроек
исчезает. Для проекта с включённым допуском EvaPulse направляет
recovery-задачу
исследовать, исправить код, запустить тесты и сделать commit. Core добавляет
capability `eva_self_development` и инструменты `eva_workspace_*` только для
такой задачи и только после стандартного permission preflight. Изменения
остаются внутри checkout, а commit закрыт тестовым gate, push — тестовым и
чистым-worktree gates Self-Development Tools. Фоновый маршрут остаётся на
primary LiteRouter; DeepSeek автоматически не вызывается и платный
fallback не включается. Без пути остаётся обычная read-only задача исследования.
Снимок Улья schema v7 отдаёт `daily_budget_usd`, число начатых задач за UTC-сутки
и среднюю длительность завершённых задач из Core event journal; при ошибке
чтения UI показывает ноль. Мок-метрики, лимит `$0.50` и демо-логи удалены.

Внутренние runtime-контракты, execution backends, безопасность, диагностика и
организация агентов не представлены отдельными вкладками: это Core/agent/model
поверхность, которой управляет ядро. В верхней панели доступны только контекстные
`Рабочая панель`, `Открыть браузер`, `Трейс` и индикатор состояния. Окно
остаётся видимым при запуске, а blocking progress UI принадлежит отдельному
`updater\EvoHimeUpdater.exe`: renderer shell больше не отображает legacy
`UpdateGate`. Main-процесс сохраняет только невидимый launch safety gate до
завершения транзакции и не отправляет Еву сразу в трей.

## Провайдеры и модели

Поддерживаются LiteRouter, OpenAI Responses API, Ollama и OpenAI-compatible
транспорт с явными профилями OpenAI, OpenRouter, Groq, Gemini, Mistral,
Cloudflare Workers AI, NVIDIA NIM, Cerebras, Hugging Face, DeepSeek, xAI,
Together AI, Fireworks AI, Moonshot, Z.AI, SambaNova, Nebius, Rout, AnyModel, UnoRouter и
generic custom;
`mock` используется только в тестах. В настройках все вендоры выбираются одним
списком, а профиль OpenAI-compatible применяется внутри выбранного пункта.
Ollama не требует ключа и ограничен loopback endpoint.
Профили и зашифрованные ключи хранятся в
`%LOCALAPPDATA%\EvoHime\shell\provider.json`; ключ доступен Core только через
окружение supervisor. Каждый OpenAI-compatible вендор хранится отдельным
профилем с независимым ключом; прежняя общая запись мигрирует при чтении.
Для LiteRouter поддерживаются несколько именованных API-ключей на ПК и
Android с выбором активного ключа; снимок аккаунта показывает тариф, кредиты,
квоты и статистику за 7 или 30 дней. Известный срок восстановления квоты Core
ожидает вне таймаута запроса и продолжает задачу, а Улей автоматически
учитывает серверные квоты LiteRouter в своём цикле наблюдения.
Ограничения LiteRouter различаются по телу ответа: HTTP `403` с
`Too many concurrent requests` и rate-limit тарифа дают `provider_rate_limited`
с безопасными кодами `concurrency_limit`/`request_rate_limit` и не считаются
отказом авторизации; явные quota/billing маркеры остаются
`provider_quota_exhausted`. Общая process-local очередь `limit_windows` по
endpoint и ключу ограничивает параллельные запросы LiteRouter (по умолчанию
один, с учётом `concurrencyLimit` и адаптивным снижением после ограничения),
разделяется обычными чатами и Ульем и освобождает слот при отмене. Повторы и
ожидание cooldown ограничены, используют `rate_limit_signal` без отдельной
подсистемы квот, сохраняют контекст запроса и не переключают модель или ключ
автоматически. `model-trace.jsonl` пишет события `provider.rate_limit_wait`,
`provider.rate_limit_exhausted` и provider diagnostics; Улей получает тот же
cooldown и ждёт восстановления в своём цикле наблюдения.
Для каждого провайдера там же сохраняются настройки паузы
между запросами: по умолчанию она выключена для всех провайдеров, и лимиты
запросов — общие для провайдера (`*`) и отдельные для моделей RPM/RPH/RPD плюс
дневная квота токенов с окном «сутки UTC» или «скользящие 24 часа». Переключение
провайдера не сбрасывает эти значения. Расход токенов учитывается отдельно для
каждого маршрута, поэтому исчерпанная квота блокирует новые запросы этого
маршрута, не смешиваясь с другими аккаунтами и Ульем.

Есть два разных маршрута выбора модели:

1. выбор API-модели передаётся в Core для следующего запроса и не требует
   перезапуска Core;
2. выбор активного API-профиля автоматически сохраняется и перезапускает Core
   после обновления окружения; отдельное подтверждение выбора не требуется.
   Изменение ключа или endpoint сохраняется отдельным действием формы и также
   перезапускает Core;
3. выбор модели Codex CLI сохраняется в `shell\codex.json`, после чего shell
   перезапускает Core, чтобы новый запуск Codex получил выбранную модель.

Каталог моделей для API и Codex получается динамически. Токены ChatGPT и
cookies не читаются и не сохраняются EvoHime. Панель чата показывает выбранный
режим, профиль и модель; автоматического переключения на другой backend нет.

Для Ollama каталог разделён на установленные модели и рекомендации для
скачивания. Рекомендации Core строятся по snapshot устройства: CPU, ОЗУ,
свободному месту и VRAM/GPU. Скачивание выполняется через Core и native Ollama
`/api/pull`; renderer не обращается к Ollama напрямую.
Если Ollama отсутствует, настройки предлагают установить её через main-owned
сервис: официальный `OllamaSetup.exe` потоково скачивается по HTTPS, запускается
отдельным процессом и после завершения проверяется loopback API. Если Chromium
возвращает `net::ERR_BLOCKED_BY_CLIENT`, main повторяет только загрузку через
Node transport; allowlist URL, bounded-размер и проверка Windows-заголовка
сохраняются. Промежуточный installer удаляется.

## Задачи и расписания

`ProjectSidebar` является точкой выбора workspace и чата. `TaskTimeline`
отображает поток Core-событий, approval и recovery; renderer не выполняет
инструменты и не владеет бизнес-логикой.

`ScheduledPanel` получает schedules через `automation.listSchedules` и меняет
активность через `automation.setScheduleEnabled`. Список ограничен 64
элементами, отображает owner (`user` или `workspace`), UTC-время, revision и
последний слот. Приостановленные записи явно помечаются как `paused`. Для
готового invocation preset `WorkflowPanel` сохраняет расписание с pinned
snapshot (`preset_id`, revision и content hash), а Core при необходимости
идемпотентно создаёт auto-definition. Доступны запуск сейчас, удаление без
удаления истории, просмотр runs/events и просмотр результата в automation-чате.

Core остаётся владельцем lifecycle: scheduled preset публикует
`automation.run_started` и `automation.run_finished`, а shell создаёт
идемпотентный чат по `automationRunId` и сохраняет `automationScheduleId` в
метаданных чата. Renderer получает только bounded IPC projection; prompts,
credentials и runtime state в UI не хранятся. CI должен подтвердить полный
сквозной сценарий после push.

Функциональность background execution не представлена отдельной вкладкой и
остаётся Core-owned контрактом: authenticated command 262/event 107 передаёт
redacted проекцию detached runs, schedules, queues, waits и immutable attempts.
Core
принимает `background-execution/v1`, хранит snapshots и wakeups в schema v103,
выполняет restart reconciliation и не считает отсутствующий effect adapter
успешным: результатом остаётся `runtime_adapter_unavailable`.

`OperationsPanel` объединяет пользовательский self-repair, память и pending
items, child-задачи, Pulse, инструменты, локальный индекс workspace, refinement
и ambient proposals. Пока Core не находится в полностью подключённом состоянии,
карточки памяти, child jobs, Pulse и инструментов показывают состояние как не
подтверждённое, а не подменяют отсутствующую проекцию нулевыми счётчиками или
успешным статусом. Ошибки недоступных optional adapters остаются typed
`unavailable` и не превращаются в успешный эффект.

## Пользовательский self-repair

Repair считает уникальные live internal task failures, исключая replay,
сбои провайдера, пользовательские ограничения и собственные ошибки repair.
Ограниченный digest хешей task ID и групп ошибок сохраняется между запусками;
старый накопленный счётчик не пересчитывается по неполной истории. Пользователь
может экспортировать безопасные группы и до 256 новых записей на очередь,
архивировать очередь явно (не считать ошибки исправленными); архив хранит
до восьми пакетов подробностей и общий накопленный счётчик, а digest
доставленных задач сохраняется для dedup. Read-only
ожидание CI сохраняется после restart; прерванные изменяющие стадии требуют
явного повторного запуска. Support bundle показывает количества неизвестных
эффектов, просроченный lease и состояние каталога tools, а проверка провайдера
явно обозначена как metadata-only, без платного сетевого запроса.

Self-repair запускается только действием пользователя из `OperationsPanel` и
работает в изолированном checkout. До запуска пользователь обязан выбрать
provider и model; выбранная пара сохраняется в статусе repair-run и переносится
через diagnose, commit, push и restart. Каждый из этих этапов требует отдельного
подтверждения. Автоматического ремонта, автоматического push и фонового
перезапуска рабочей сессии нет.

Repair не редактирует выбранный пользователем workspace и не меняет
установленный клиент. Защищены `AGENTS.md`, `.project`, CI workflows, installer,
updater, supervisor, receipts, security-файлы и `.env*`. Push допускается только
в настроенную ветку после подтверждения пользователя и зелёных проверок.

## Данные и границы безопасности

- данные и backup: `%LOCALAPPDATA%\EvoHime` или `EVOHIME_DATA_DIR`;
- Core log: `%LOCALAPPDATA%\EvoHime\logs\<YYYY-MM-DD>\core.jsonl` (суточный
  каталог UTC, ротация сегментов `core.<n>.jsonl` по 32 MiB, хранение 14 дней),
  плюс модельные трейсы `model-trace.jsonl` и `audit.jsonl` в том же суточном
  каталоге; при старте Core удаляет суточные каталоги старше 14 дней и старые
  корневые `core.jsonl` / `supervisor.jsonl` / `model-trace.jsonl` /
  `audit.jsonl` старше 25 часов;
- supervisor log: `%LOCALAPPDATA%\EvoHime\logs\<YYYY-MM-DD>\supervisor.jsonl`
  (та же суточная раскладка и ротация, очистку выполняет supervisor);
- состояние shell: `%LOCALAPPDATA%\EvoHime\shell\`;
- update transaction: `%LOCALAPPDATA%\EvoHime\update-state\`; при ошибке worker сохраняются точная причина и отдельное поле `error`, а Electron отображает явную фазу `failed`;
- экспорт событий выполняется JSONL через `LocalDatabase::export_events_jsonl`.

Persistent Agent Organization Registry v1 хранится в Core-owned SQLite schema
92. Он сохраняет durable agent identity, reporting history, exact Goal/role
profile references и assignments к уже существующим task/run/team-session/
handoff; новый runtime или scheduler не создаётся. Startup recovery помечает
потерянные assignment sources как `unknown_after_restart`. Cost projection
сейчас явно `unavailable`, потому что agent-keyed authoritative ledger ещё не
существует.

Миграции SQLite транзакционны и создают backup до изменения схемы. Named pipe
аутентифицируется launch context и HMAC proof; роли `shell`, `listener` и `cli`
разделены. Approval, sandbox, таймауты, отмена, bounded frames и redacted
diagnostics обязательны для опасных операций. Подробная модель границ — в
[`../SECURITY.md`](../SECURITY.md) и [`architecture.md`](architecture.md).

## Модульность и узкие проверки

Основные Core и IPC-домены разделены на обычные Rust-модули с отдельными
тестовыми файлами; крупнейшие исходные файлы checkout находятся в пределах
лимита 2000 строк. Doctor дополнительно проверяет размер исходников, число
`include!` и наличие индексов горячих SQLite-запросов. Context Budget Manager
использует `Arc` для крупных payload-ов, выполняет initial pruning in-place и
считает fallback estimator, а workflow
runtime переиспользует canonical hash, ограничивает глубину графа 64 узлами и
публикует bounded dispatch metrics.

## Execution Trace Evaluation (план 184, закрыт 2026-12-18)

Trace v1, Core capture, детерминированная оценка, Benchmark Matrix и CLI
подключены. Core проверяет наблюдённые события и подписанные квитанции,
изолирует run/attempt и ограничивает объём чтения. Неполные данные не дают
pass. Обычные runs без capture сохраняют digest-only путь. Контракт находится
в [review-quality.md](architecture/review-quality.md), CI evidence — в
[release-evidence.md](release-evidence.md).

## Declared analysis kernel tool (план 192, этап 1)

Kernel уже существовал как Core-owned runtime, но не был объявлен ни одним
инструментом, поэтому агент не мог его вызвать. Этап 192.1 добавляет
декларацию и host-контракт без второй реализации dispatch:

- `crates/tool-runtime/src/tools/analysis.rs` объявляет `run_analysis`
  (canonical schema, пустые permissions, `ReadOnly`, `approval = Never`,
  `workspace_scope = "task"`, bounded inline размер), а
  `builtin_input_schema` возвращает эту схему вместо заглушки;
- `crates/tool-runtime/src/kernel_host.rs` объявляет трейт `KernelHost` и
  bounded типы запроса/результата с stable typed кодами ошибок;
- `ToolRegistry` получает `Option<Arc<dyn KernelHost>>`, builder
  `with_kernel_host` и accessor; без host `run_analysis` зарегистрирован, но
  каждый вызов возвращает `analysis_kernel_unavailable` — in-process fallback
  отсутствует;
- `catalog_preflight_input("run_analysis")` проходит объявленную схему, поэтому
  инструмент остаётся в авторизованном snapshot;
- `classify_call_risk("run_analysis")` = `None`.

Этапы 192.2–192.3 также реализованы в исходниках: `CoreKernelHost` подключён к `ToolRegistry::with_kernel_host` в `main.rs` поверх общей с `IpcBridge` карты `analysis_kernels`, добавлена IPC-команда `ListAnalysisKernels` (tag `291`) и панель `AnalysisKernelPanel` в `OperationsPanel`; Rust CI подтверждается после push. (Исторически этап 192.1 не создавал host-реализацию и вкладку «Анализ»:)
они остаются этапами 192.2–192.4, и до их реализации вызов из агента
завершается typed `unavailable`. Значения объектов, inline result и абсолютные
пути в декларацию, каталог и логи не попадают.

## Provider failure classification

Исторический сбой `4ad79c10-6bdf-43ab-9934-d1e0de261c3f` показал, что общего
`task.failed` и кода классификации недостаточно для диагностики: provider body
и безопасные поля JSON error терялись до записи trace.

Исправлено в исходниках:

- `ProviderError::http_status` и `ProviderError::failure_code` в
  `evohime-model-gateway` извлекают HTTP status из формата adapter-сообщения и
  дают bounded код без provider text, URL и секретов;
- `classify_provider_error` — единый контракт для gateway fallback loop и Core
  resilience policy: `401`/`403`/`402`/`404` и прочие `4xx` — `InvalidRequest`
  без retry и circuit, `429` — cooldown, timeout/connect и `5xx` — повторяемые;
- Core публикует точный код отказа (`provider_auth_rejected`,
  `provider_quota_exhausted`, `provider_model_not_found`,
  `provider_rate_limited`, `provider_request_rejected`, `provider_timeout`,
  `provider_unreachable`, `provider_unavailable`, `provider_configuration`) в
  `task.failed` projection и в trace (`http_status` в `provider.error_*`);
- renderer показывает по этому коду понятную причину и подсказку в баннере
  восстановления и в ленте диалога (единый `failureReasonText`), а неизвестный
  код по-прежнему выводится как есть;
- adapter теперь сохраняет для `provider.error_*` bounded
  `provider_diagnostics`: JSON error type/code/param/message, безопасный request
  ID и метаданные размера тела. Сырые response bodies, authorization headers и
  URL не пишутся; текстовые поля проходят Core redaction перед trace. Событие
  дополнительно связывает отказ с номером попытки, выбранной моделью и
  назначением вызова. Для известных причин (модель не найдена, лимит контекста,
  неподдерживаемый параметр) Core также публикует отдельный actionable code.

## Delivery requirements и tool loadout

Задача `d2aeef9c-cb8f-4d08-b253-f0bb664b012c` в установленной версии показала
блокер: intent router классифицировал смешанный запрос как `inspect` (слова
«проверь/найди/покажи» перевесили «добавь»), adaptive catalog выдал только
read-only инструменты, а delivery gate продолжал требовать
`write`, пока не исчерпались 32 итерации; в UI оставался общий
`task_failed`.

Исправлено в исходниках:

- explicit mutation keyword побеждает read-only этап независимо от числа
  совпадений; отрицание распознаёт общий предикат
  `evohime_context_budget::loadout::contains_unnegated_keyword`, который
  используют и router, и `DeliveryRequirements`;
- adaptive catalog добавляет к лексическому top-N только уже авторизованные
  инструменты, без которых требование поставки невыполнимо; permission
  preflight является источником истины по mutation, поэтому в режиме полного
  доступа модель получает write-инструменты независимо от формулировки
  prompt, а в режиме подтверждения — при явном mutation-слове; в полном
  доступе каталог сохраняет и рабочий набор агента (filesystem, shell, git
  status/diff/commit), поэтому лексический top-N не сужает выбор из композера;
- невыполнимые требования не превращаются в отказ: Core снимает их с
  bounded trace `task.delivery_requirements_degraded`, осмотр без изменения и
  без явной команды тестов не требует сборки, а три одинаковых gate-запроса
  подряд означают остановку требований с возвратом ответа модели;
- redacted `task.failed` projection различает `tool_iteration_limit` и
  общий `task_failed`, renderer показывает причину по коду.

Exact-SHA CI по этому изменению ожидает результата.

### Лимит шагов и недоступный patch

Задача `ac4358e2-09a7-461b-bbbc-9a5487018497` («добавить в композер вложение файлов через ctrl+v») в установленной версии с моделью `glm-5.3-flash-cheap:free` за 32 итерации сделала 31 успешный read-only вызов и ни одной правки, затем завершилась `task.failed` с `error_code=tool_iteration_limit` и без итогового текста. В model trace этой задачи в списке tools отсутствовал `edit`: runtime требовал `expected_hash`, а catalog probe и declared schema его не передавали, поэтому probe не проходил preflight и инструмент молча выпадал из набора модели.

Исправлено в исходниках:

- `edit` объявляет `expected_hash` обязательным в схеме и runtime, а его catalog probe передаёт placeholder: без этого preflight отклонял probe, инструмент выпадал из набора модели, и правка существующих файлов была недоступна; Core по-прежнему подставляет хеш последнего чтения, если модель опустила поле;
- сверх лимита tool-итераций цикл делает один дополнительный tool-free вызов: инструменты убираются из запроса, напечатанный tool call не исполняется, при невыполненных требованиях к результату или остановке шага выдачи результата Core выставляет `terminal_status=budget_exhausted` для непосредственной отправки `TaskCompleted`. Передачу статуса при отложенном завершении ещё нужно подтвердить по плану 193.
- для задачи с обязательным изменением Core считает успешные шаги без правки и на 6/12/18-м шаге добавляет bounded guidance перейти к `edit` или `write` (`task.delivery_mutation_nudge`), максимум три раза.

### Схемы инструментов и ложные повторы

Работа через Еву выявила дефекты, которые отклоняли корректные шаги агента
без понятной причины.

- `builtin_input_schema` для 27 зарегистрированных инструментов не имел явной
  ветки и возвращал fallback с единственным полем `input`. Модель видела эту
  схему, отправляла `{"input":{}}` в `git_status` и получала
  `this tool does not accept input`. Теперь явные схемы объявлены для
  `git_status`/`git_list_changed_files` (пустой объект), каждого git-инструмента,
  `file_stat`/`mkdir`, `logs_*`, `cargo_*`, `archive_*` и legacy
  `browser_session_*`; тест
  `no_registered_builtin_tool_falls_back_to_the_generic_input_schema` не даёт
  вернуть заглушку.
- `git_diff` делил схему с `git_log`/`git_show`/`git_blame`/`git_pull`/`git_push`
  и объявлял `reference`, `remote`, `branch`, `force`, `max_count`, которых его
  исполнитель не читает. Схемы разделены, а `DiffInput` отвергает неизвестные
  поля через `serde(deny_unknown_fields)`: вызов с `reference` больше не
  превращается в diff всего дерева.
- `RecentToolCalls::forget_reads` существовал, но не вызывался, поэтому повтор
  `read` или `git_status` после правки удалялся как дубликат с
  guidance «Его повтор удалён Core». Теперь успешная правка или коммит
  сбрасывают окно read-only сигнатур, включая `git_status` и `git_diff`.
- Recovery-подсказка для инструмента без аргументов требует передать `{}`
  вместо вывода бесполезной схемы `{"type":"object"}`.

### Проверка аргументов по объявленной схеме

Схемы инструментов объявляли закрытый набор полей (`additionalProperties: false`), но в рантайме не проверялись: адаптер читал только известные поля, поэтому опечатка модели в имени поля молча превращалась в значение по умолчанию.

- `ToolRegistry` теперь сверяет аргументы с `input_schema` манифеста до вызова адаптера на обоих путях исполнения — обычном и после approval; лишнее поле, неверный тип или пропущенный обязательный аргумент возвращают `InvalidInput` с именем инструмента.
- Скомпилированный `jsonschema::Validator` кэшируется по паре «id инструмента + текст схемы»: перерегистрация с другой схемой не переиспользует устаревший валидатор, а несобираемая схема отклоняет вызов, а не пропускает его.
- Служебный флаг `dry_run` снимается до проверки: это флаг реестра, а не аргумент инструмента.

### Размазанный цикл одинаковых чтений

Задача `9f12a8de-26e4-432f-84f8-e790254d4c44` («прикреплять файлы любые, а не
только из выбранного проекта») на модели `openai/gpt-5.6-luna@main` за 24
минуты сделала 167 итераций только с read-only вызовами: `TaskTimeline.tsx`
читалась 74 раза, из них 25 раз — абсолютно одинаковым вызовом (52 идентичных
вывода), правок — ноль, итогового текста после стартового — не было. Скользящее
окно `RecentToolCalls` (8 сигнатур, до 3 повторов) не останавливало цикл:
чередуясь с другими вызовами, одинаковые чтения каждый раз «заново» проходили
окно. Задачу прервал аварийный выход Core (health timeout, код 1, без записи в
core-лог) — второй такой тихий сбой за вечер, оба во время активной задачи.

Исправлено в исходниках:

- `recovery::LifetimeToolCallBudget` — пожизненный бюджет задачи: одинаковый
  вызов (по канонической сигнатуре) исполняется не более 5 раз за задачу
  (`task.lifetime_duplicate_call_blocked`), независимо от скольжения окна;
- после 6 блокировок повторов без успешной мутации Core принудительно делает
  tool-free шаг и требует текстовый итог
  (`task.duplicate_loop_force_final_scheduled` / `..._answer`), так что цикл
  чтения больше не может съесть лимит задачи без результата;
- успешная мутация сбрасывает бюджет и счётчик блокировок: перечитать
  изменённый файл или перезапустить те же тесты после правки по-прежнему можно.

Тихие аварийные выходы Core под нагрузкой остаются неразобранными: в core-логе
нет ни записи об ошибке, ни причины; нужен отдельный разбор с воспроизведением.

### Read coverage и typed budget_exhausted (план 193.2)

Приоритетный срез плана
[193.2](plans/193-2-core-agent-coordination-loop-guards-and-session-recall.md):

- `recovery::ReadCoverage` подключён в agent loop: успешный `read` записывает
  фактически возвращённые строки вместе с ревизией файла (`content_hash` из
  structured результата), номером шага, известной длиной файла и признаком
  того, что окно целиком дошло до модели. Повторное чтение уже покрытого
  диапазона при неизменной ревизии не читает файл заново, а возвращает
  bounded-указание на предыдущий результат: строки, шаг и ревизию
  (`tool.read_coverage_no_progress`). Окно, выходящее за известный EOF,
  сравнивается только с существующими строками; частичное пересечение
  диапазонов (например, постраничное чтение следующего окна), неизвестная
  ревизия и предыдущий результат, обрезанный bounded-превью, исполняются
  обычным чтением.
- После успешной мутации (`write`/`edit`) покрытие изменённого пути сбрасывается,
  а наблюдённая ревизия обновляется из результата правки: контрольное
  перечитывание файла после правки исполняется и возвращает новый текст.
- `CoreEvent::TaskCompleted` получил additive-поле `terminal_status`. На прямом
  пути задача с невыполненными delivery-требованиями на резервном tool-free
  шаге получает `budget_exhausted` (`TASK_TERMINAL_BUDGET_EXHAUSTED`). Общие
  преобразования сохраняют поле в journal, conversation trace (`status_payload`)
  и IPC-проекции. Отложенное завершение (`defer_completion_event`) и перенос
  статуса через родительскую задачу этим контрактом пока не покрыты. Поле не
  содержит счётчиков шагов и вызовов инструментов.

Ограничение: повтор, отвеченный указателем на прошлый результат, не добавляет
шагу прогресса (контент не возвращается), но сам шаг модельного вызова
расходуется, как и у соседнего duplicate-guard; полностью «бесплатные» шаги
требуют отдельного изменения подсчёта итераций.

### Аудит поверхности инструментов (2026-11-26)

- Dispatch `ToolRegistry` сведён к одному `dispatch_builtin`; путь после
  durable approval больше не теряет `git_log`, `git_show`, `git_blame`,
  `git_list_changed_files` и `workflow_*` (раньше они возвращали `UnknownTool`).
- В post-approval проверке прав `NeedsApproval` для второго разрешения вызова
  теперь даёт `ApprovalMismatch`: одобрение одного permission (`archive_create`
  требует два) не запускает инструмент с частичной авторизацией.
- `mcp_call` объявляет модели `server_id`/`tool_name`: Core разрешает их в
  `url`/`method` до вызова исполнителя, поэтому схема и runtime согласованы.
- `run_script` проходит собственную проверку egress по аргументам, а
  разрешение интерпретатора берётся из закрытого allow-list; раньше
  `validate_program_name` отклонял любой абсолютный путь к `pwsh`/`python`.
- Retired `browser_session_*` остаются зарегистрированными, но исключены из
  каталога модели; `bash`, `eva_workspace_run_command` и
  `run_script` отнесены к риску `High`.
- Ограничение: policy-subject для namespaced-путей (`uploads/`, `outputs/`,
  `scratch/`) вычисляется до namespace-резолва; см.
  `docs/architecture/context-knowledge.md`.

### Канонический лексикон tool id

Имена инструментов больше не подменяются перед отправкой провайдеру: id равен
`read`, `git_status`, `git_worktree_create` и попадает в prompt,
provider-запрос, журнал и receipt без преобразований.

- `provider_function_name` удалён из `crates/model-gateway/src/tools.rs`;
  `wire_tools` и `response_tool` только снимают Core-owned `manifest_hash` и
  schema-ключи, которые не принимает upstream.
- `adaptive_tool_catalog::resolve_tool_call_name` заменил
  `canonical_tool_call_name` и принимает историческую точечную форму только
  внутри активного loadout: алиас не расширяет authority.
- `ToolRegistry::resolve_tool_id` и `manifest_for` принимают `git.diff` для
  durable записей и старых клиентов; `preflight` и все пути `execute*`
  разрешают имя через него, поэтому историческая строка не становится
  доступом к незарегистрированному инструменту.
- `canonical_tool_id` нормализует списки в сохранённых capability, skill и
  prompt-strategy пакетах; `legacy_parser` канонизирует имя разобранного
  текстового вызова, поэтому в новое состояние не попадает точечная форма.
  Для вызова из обычного текста нужны явное действие с аргументом или JSON-блок
  с именем инструмента и параметрами. Core сверяет такой вызов с инструментами
  текущего шага. В `grep` одиночный псевдоним `pattern` или `text` приводится
  к `query` до проверки схемы. Конфликтующие поля по-прежнему отклоняются.
- Эвристики, выводившие смысл из позиции точки, переведены на
  `tool_namespace` (`context_budget`, `registry`, `trace_diagnostics`,
  `conversation_event_log`, `legacy_parser`, continuation gate). Имена
  событий IPC (`git.status`, `memory.search`, `workflow.started`) остались в
  прежней форме: это отдельный лексикон, а не tool id.
- `permissions.json`, `workspaces.json` и `chats.json` миграции не требуют:
  первые адресуют `Permission`-enum, остальные tool id не хранят.
  `EXPECTED_TOOL_COUNT` больше не задаётся литералом: он выводится из
  `evohime_tool_runtime::BUILTIN_TOOL_COUNT`, который сверяется с фактическим
  результатом `bootstrap` тестом реестра.

### Короткий агентский лексикон инструментов (план 204, закрыт 2026-11-29)

Канонические имена базовых инструментов сокращены до привычных агенту слов;
длинные внутренние префиксы из каталога модели удалены полностью:

| Было | Стало |
| --- | --- |
| `filesystem_read` | `read` |
| `filesystem_write` | `write` |
| `filesystem_patch` | `edit` |
| `filesystem_search` | `grep` |
| `filesystem_list` | `list_dir` |
| `shell_execute` | `bash` |
| `http_fetch` | `web_fetch` |
| `filesystem_delete`/`move`/`copy`/`stat`/`mkdir` | `file_delete`/`file_move`/`file_copy`/`file_stat`/`mkdir` |
| `process_run` | удалён: его роль полностью покрывает `bash` |

- `glob` ищет файлы по обязательной маске (`**/*.rs`,
  `crates/*/Cargo.toml`), а `list_dir` перечисляет один каталог. Обе операции
  сохраняют обход внутри `WorkspaceSandbox` и пропускают `.git`, `node_modules`,
  `target` и другие сгенерированные каталоги; пустой `pattern` больше не
  включает листинг.
- `process_run` удалён из реестра (`BUILTIN_TOOL_COUNT` 80 → 79), из JSON-схем
  и из `ExecutionPolicyProfile::default_for`; политика исполнения применяется к
  `bash` и `run_script`.
- `tool_namespace` получил явную таблицу `NAMESPACED_TOOL_FAMILIES`: короткий id
  не содержит разделителя, поэтому capability-группировка (`filesystem`,
  `shell`, `http`) объявлена для него напрямую и не выводится из позиции точки.
- `context_budget::is_mutation_tool` дополнительно сверяется с явным
  `MUTATION_TOOL_IDS` (`write`, `edit`, `file_*`, `mkdir`, `bash`,
  `run_script`): короткие имена больше не содержат эффект-слово, на которое
  опирался прежний маркерный список.
- `Permission`-enum не менялся: `shell_execute` и `filesystem_read` остаются
  именами разрешений, а не инструментов. `permissions.json` и сохранённые
  workspace/chat records миграции не требуют.
- Транскрипты и receipts, записанные до переименования, продолжают читаться:
  renderer сводит исторический id к короткому через `canonicalTool`, а
  `ToolRegistry::resolve_tool_id`, `legacy_parser` и `child_executor` принимают
  прежние формы только для уже сохранённых записей и не расширяют authority.
- JSON-схемы переименованы в `crates/tool-runtime/schemas/` (`read.json`,
  `write.json`, `edit.json`, `grep.json`, `bash.json`) и добавлены
  `glob.json`/`list_dir.json`; тесты реестра проверяют, что старые имена больше
  не резолвятся, а короткие образуют полный набор.
- Лексическое расширение адаптивного каталога понимает английские
  `find`/`search`/`grep` наравне с русскими основами, поэтому запрос
  «find needle» оставляет `grep` в loadout; при разрешённой mutation
  `write`/`edit` входят в loadout как обязательные и не вытесняются
  `tool_schema_reserve`.
- `list_dir` не принимает `pattern` и не ищет по маске: листинг каталога и
  поиск файлов больше не смешиваются в одном идентификаторе. `legacy_parser`
  направляет текстовый `glob` с одним путём в `list_dir`, а структурный вызов
  с `pattern` остаётся `glob`.
- `run_script` заменил `script_execute`: имя теперь в порядке «действие +
  объект» и читается рядом с `bash`. Право осталось `ScriptExecute`, а его
  сериализованное имя `script_execute` — это идентификатор permission, не tool
  id.
- `run_analysis` заменил `analysis_run`; инструмент по-прежнему только считает
  по переданным аргументам и не считается mutation, несмотря на слово `run` в
  имени.
- `browser_open_page` заменил `browser_open`: имя прямо говорит, что инструмент
  открывает страницу, и не путается с legacy `browser_session_navigate`.
  `web_fetch` остался отдельным инструментом для сырого HTTP-ответа.
- `workflow_status`/`workflow_catalog` стали `workflow_get_status`/
  `workflow_get_catalog`, `git_changed_files` — `git_list_changed_files`, а
  `agent_run` — `run_agent`: у всех четырёх в имени появилось действие.
  Внутренние `agent_run_*` таблицы журнала не переименовывались, это не tool id.

### Действие в имени Git-инструмента (2026-11-29)

Инструменты с обязательным полем `action` разделены на отдельные операции, так
что имя само сообщает, что произойдёт:

| Было | Стало |
| --- | --- |
| `git_branch` | `git_branch_list`, `git_branch_create`, `git_branch_switch`, `git_branch_delete` |
| `git_tag` | `git_tag_list`, `git_tag_create`, `git_tag_delete` |
| `git_stash` | `git_stash_list`, `git_stash_push`, `git_stash_pop`, `git_stash_apply`, `git_stash_drop` |
| `git_remote` | `git_remote_list`, `git_remote_add`, `git_remote_remove` |
| `eva_workspace_git` | `eva_workspace_git_status`, `eva_workspace_git_diff`, `eva_workspace_git_commit`, `eva_workspace_git_push` |

- `BUILTIN_TOOL_COUNT` вырос с 79 до 94: разделение сохраняет все прежние
  операции, включая `git_stash_apply`, `git_stash_drop` и
  `eva_workspace_git_push`, а листинг каталога вынесен в отдельный `list_dir`.
- Старые идентификаторы не регистрируются и резолвятся в `UnknownTool`;
  исторические подписи в интерфейсе остаются, поэтому старые записи
  транскриптов читаются без миграции.
- Input schemas каждой операции перечисляют только её собственные поля;
  обязательного `action` больше нет ни в одном объявлении.
- Адаптивный каталог по-прежнему находит семейство по токену `branch`, `tag`,
  `stash`, `remote`, а глаголы `create`, `switch`, `delete`, `list`, `save`,
  `push` уточняют нужную операцию.

### Инструмент `shell`: командная строка оболочки платформы (2026-12-10)

`bash` запускает только одну программу напрямую, поэтому конвейеры, переменные
и циклы получили отдельный инструмент `shell`
(`crates/tool-runtime/src/tools/command_shell.rs`):

- `command` — целая командная строка. На Windows её выполняет `pwsh`, а без
  него Windows PowerShell; на других системах — `sh`. Интерпретатор зафиксирован
  при сборке и не выбирается моделью.
- Команда (до 64 КиБ) на время запуска лежит в закрытом временном скрипте,
  который удаляется после завершения, ошибки, таймаута или отмены. Запуск идёт
  через общий `run_bounded_process`: scrubbed environment, Job Object,
  ограниченный вывод, таймаут (по умолчанию 60 с, максимум 300 с) и проверка
  egress по тексту команды.
- Вывод PowerShell приводится к виду POSIX-оболочки: UTF-8, без
  ANSI-раскраски и progress-записей; код выхода последней команды становится
  кодом выхода вызова. Нечитаемые в UTF-8 байты больше не обрывают вывод
  `bash` и `shell`.
- Право — `ShellExecute` (по умолчанию `Ask`), риск `High`. Решение разрешения
  берётся самое строгое по всей команде и по каждой инструкции цепочки, поэтому
  правило `cargo *` → Allow не разрешает `cargo test; <другая команда>`, а
  правило Deny срабатывает в любом месте цепочки.
- `shell` входит в рабочий набор полного доступа, в роли Hive `implementer`,
  `tester`, `releaser` и в список командных инструментов Hive; для read-only
  субагентов и дочерних задач он закрыт, как и `bash`. Обязательную проверку
  доставки (`git diff --check`, тесты) по-прежнему выполняет `bash`.
- `BUILTIN_TOOL_COUNT` вырос со 104 до 105; в интерфейсе инструмент
  показывается как «Выполняю команду оболочки», а подтверждение содержит
  весь текст команды.

## Подтверждённые проверки checkout

Этап 192.1 опубликован в `origin/main` коммитом
`51c6860484c9b25196f53add11e24477565e11d9`. Exact-SHA проверки завершились
успешно: Core workflow `43327009208`, Rust documentation `43326924666`,
module router `43326924778` и compatible release manifest `43329493376`.
Эти результаты подтверждают этап 192.1, но не заменяют runtime integration и
recovery этапа 192.2. Исторические baseline и результаты сохранены в
[`release-evidence.md`](release-evidence.md).

В `core.yml` независимые задания выполняются параллельно, публикация Core
требует их успешного завершения. Библиотечный тестовый бинарник Core
компилируется один раз в `core-unit-build` (`cargo test --locked --no-run --lib`).
Два задания матрицы `core-unit` получают один артефакт с SHA-256, SHA коммита,
ID запуска и полным списком тестов. Группы heavy (IPC и симуляция инструментов)
и rest проверяются через фактический `--list`: непустые, без пересечения, в
сумме покрывают весь список. Перед запуском каждая группа заново сверяет
артефакт и список, после запуска — число прошедших и отфильтрованных тестов;
неизвестный результат не считается успешным. Оба задания блокируют публикацию.
Интеграционные и вспомогательные тесты остаются отдельными проверками.
В `core-integration` флаги `--bins --test '*'` выбирают бинарные цели и все
интеграционные тесты. Флаг `--tests` включил бы и библиотечные тесты повторно.
Метрики хранилища попадают в лог через `--show-output` за тот же прогон.
Примеры только компилируются. Задание `core-support` проверяет шесть
вспомогательных библиотек со своим кэшем, включая Windows-only библиотечные
проверки межпроцессных блокировок допуска обновления. Тесты документации выполняет
`rustdoc.yml`. Контракт проверяет
`scripts/module-router.tests.ps1`. В `windows.yml` для каждого пакета действует
отдельный лимит времени через `Invoke-BoundedCargoTest`.

Ключи `Swatinem/rust-cache` разделены по платформе, архитектуре и назначению
задания. У Core отдельные кэши для релиза Windows, Clippy, модульных тестов,
интеграционных тестов и Linux. Релиз Windows и сборка unit harness дополнительно
кэшируют локальные зависимости; ключ учитывает их транзитивный состав из
Cargo.lock и хэши отслеживаемых исходников и общих входов. При частичном
или отсутствующем совпадении кэша все локальные пакеты очищаются перед сборкой,
при точном — только Core. Обновлённое ядро всегда пересобирается и не попадает
в постоянный кэш после выгрузки артефакта. CI-only push в файлы этого механизма
запускает переиспользуемый `core.yml` через `core-ci-validation.yml`
с `validation_only=true`, без смены версии или перепубликации Core.
Скорость и объём кэша необходимо подтвердить в CI. Rustdoc использует
собственный кэш.
В `module-native.yml` тесты с проверкой форматирования, релизная сборка
и Clippy выполняются параллельно. У каждого задания свой кэш с именем модуля.
Публикация использует артефакт релизной сборки и требует успеха всех трёх заданий.

После завершения module router, Android APK или Rust documentation очистка
кэшей учитывает бесплатную квоту 10 ГиБ. Перед удалением проверяется отсутствие
активных запусков main, чтобы не вытеснять кэши незавершённых сборок; при
ошибке получения статуса удаление не начинается. При проверке исключаются только
сами workflow обслуживания кэша и истории Actions по точному пути: ни один из
них не собирает и не публикует модули.

Очистка истории Actions (`actions-history-cleanup.yml`) работает по расписанию
в 00 минут каждого часа (запуск может задержаться на стороне GitHub) или при ручном запуске (по умолчанию dry run). Лимит — до 600 завершённых запусков за проход. При push изменений
её политики выполняются только проверки, без права удаления. Отдельная группа
concurrency не связывает эти проверки с плановым обслуживанием. Удаляются только
завершённые запуски старше 7 дней с повторной проверкой статуса и артефактов;
последние пять запусков каждого workflow, последний успех, ссылки из документации
и действующие артефакты защищены. Сервисное обслуживание истории не блокирует
push и не входит в обязательный CI gate согласно `AGENTS.md`. Сборки, публикации,
manifest и очистка кэшей сохраняют прежние блокирующие правила.

Целевой объём по умолчанию 9 ГиБ, срок неиспользования — 168 часов.
При превышении бюджета сначала освобождаются кэши других веток и крупные
записи неактивного sccache, затем более старые поколения rust-cache прочих
модулей и остальные кэши main. Мелкие записи sccache (менее 1 МиБ) не должны
исчерпывать лимит удалений до освобождения основного объёма. Кэши Core
вытесняются последними.
Эксперимент включается переменной репозитория `EVOHIME_CORE_SCCACHE=true`.
Удаляется не более 240 записей за запуск с ограничением времени удаления
120 секунд, без параллельных изменений API. Остаточное превышение бюджета
фиксируется предупреждением. Отчёт показывает количество и объём кэшей
по группам: другие ветки, неактивный sccache, прочие main и Core. Синтетические
регрессионные тесты выполняются до любого удаления. Проверка форматирования
в Core, native modules, updater и verifier выполняется до восстановления кэша.
Rust-тесты Android используют line-tables-only и отключённую incremental
компиляцию для снижения размера кэша при сохранении проверок.

В `ui-bundle.yml` Vitest распределяет тестовые файлы между двумя параллельными
заданиями через `--shard`. Внутри каждого задания файлы выполняются последовательно.
Второе задание также проверяет протокол и типы, собирает и загружает архив UI.
Публикация ждёт успеха обоих заданий.

В GitHub Actions на вкладке Summary у запусков модулей и установщика через
`workflow_dispatch` есть отчёт «Производительность CI». После публикации или
ошибки отдельное задание с правами чтения показывает время от старта запуска
до конца основных заданий, сумму их длительностей, ожидание от создания
задания до старта, пять самых долгих шагов и размер артефактов. Для Rust
по логам считаются строки Cargo `Compiling`, размер восстановленного кэша,
длительность шага кэша, точные и частичные попадания, промахи и конфликты
записи. Недоступные сведения отмечены прочерком или знаком вопроса.

Сравнение использует медиану до десяти предыдущих успешных запусков того же
workflow, события и ветки. Задания сопоставляются по имени. Повторные попытки
и неуспешные сборки не сравниваются. Рост времени от 10, 25 и 50 процентов
выделяется цветом. Сырые логи в отчёт не попадают.

Module Router собирает общую таблицу по ID фактически запущенных workflow,
включая установщик и манифест. Если отчёт модуля недоступен, Router берёт
время заданий из API без исторического сравнения. Время Router включает
ожидание дочерних отчётов. Время модулей исключает их собственное задание
отчётности. JSON доступен в артефакте `ci-performance-<номер попытки>`
до 30 дней. Ошибки отчётности и замедления не блокируют выпуск.

Релизный бинарник Core для Windows собирается отдельным заданием только для
`push`/`workflow_dispatch`, поэтому pull request не платит за release-профиль
Windows. Результат нового CI-расписания подтверждается только
exact-SHA прогоном GitHub Actions.

| Проверка | Результат |
| --- | --- |
| Workspace RAG decode regression | PASS; valid/invalid/empty UTF-8 и UTF-16LE/BE |
| `cargo test --locked -p evohime-tool-runtime` (локально, после этапа 192.1) | PASS: 172/6/8/3 теста, 2 ignored (worker/network smoke) |
| `cargo test --locked -p evohime-core --lib` с `RUST_MIN_STACK=33554432` | PASS: 1100 тестов, 0 failed; на дефолтном стеке libtest бинарник падает `STATUS_STACK_OVERFLOW`, поэтому локально нужен тот же стек, что в CI |
| `cargo fmt --all -- --check` и `git diff --check` | PASS |
| `cargo clippy --locked -p evohime-core --all-targets -- -D warnings` | PASS (после этапа 192.1) |
| `cargo clippy --locked -p evohime-tool-runtime --all-targets -- -D warnings` и `cargo doc -p evohime-tool-runtime --lib` с `-D missing_docs` | PASS |
| `scripts/documentation.tests.ps1` | PASS: 117 tracked text files |
| Узкие прогоны `evohime-core`: revision-precondition unit test и doc-tests `prompt_cache_planner`/`research` | PASS |
| `scripts/module-router.tests.ps1` и `scripts/ci-selection.tests.ps1` | PASS |
| Electron `npx vitest run tests/project-sidebar.test.tsx` | PASS: 3 теста |
| Electron полный `npm test` | PASS: 140 файлов, 702 теста; 1 файл и 4 теста skipped |
| Electron `npm run typecheck`, `npm run check:protocol` | PASS |
| Electron shell/updater production builds и `npm run check:bundle` | PASS |
| `scripts/documentation.tests.ps1` и `git diff --check` | PASS |
| Сравнительный benchmark latency/cache | Не выполнялся; ускорение не заявляется |
| GitHub exact-SHA CI / публикация модулей | Ожидает push; локальный workflow этого не подтверждает |

## Исторические сведения о закрытых планах

Следующие краткие записи сохранены для навигации по ранее закрытым планам. Они
не являются текущей очередью, свежим тестовым отчётом или заменой
`release-evidence.md`.

## Plan 119 — Execution Environment Profiles v1 (закрыт 2026-09-08)

Core/storage реализуют bounded profile envelope, canonical hash, typed owner
references, pinned/follow-compatible preflight, fail-closed diagnostics,
activation/current snapshots, run pinning, optimistic revision и durable
idempotency outcomes в schema v93. Поддержанные metadata adapters — routing,
backend, external-agent preset, execution policy и approval policy; остальные
owner kinds остаются typed `unavailable_owner` до появления безопасного
versioned lookup и не могут незаметно активироваться.

IPC command 260/event 105 проходит authenticated Core path, replay/resync и
Electron metadata-only projection. В исходном release evidence зафиксированы
проверки: Core profile 6/6,
local-storage profile 3/3, protocol/typecheck/focused UI 1/1, полный Electron
suite 129 files / 572 tests passed / 1 skipped file / 4 skipped tests,
production build и bundle check, native package smoke. Полный Rust suite для
затронутых crates также прошёл до финального documentation-only переноса.

## Статус очереди

Актуальный список открытых направлений и их зависимости ведутся в
[каталоге планов](plans/README.md). Планы `102`,
`118–130` и `144` реализованы и закрыты; их подтверждённые контракты находятся
в `architecture.md` и `docs/architecture/*.md`, а evidence — в `release-evidence.md`.

## Plan 176 — Guided Capability Recipes v1 (закрыт 2026-09-25)

Core предоставляет фиксированный каталог восьми typed recipes поверх
существующих workflow templates. Запуск требует точного registry-validated
binding; неподдержанные категории остаются `Unsupported`. Preflight проверяет
bounded inputs, workspace, workflow graph, grants, budgets, approvals и
revisions. Запуск создаёт обычный workflow run и immutable recipe attribution
одной SQLite-транзакцией; recovery, status и cancellation принадлежат
существующему workflow runtime. IPC commands 280–284 дают Electron bounded
catalog/preflight/run/fork projections. Fork завершённого run создаёт draft
из точного template с placeholders и без inputs, outputs, grants, secrets или
allowlists. Канонический контракт находится в
[`architecture/capabilities.md`](architecture/capabilities.md#guided-capability-recipes-v1).

## Plan 132 — Durable Background Execution Plane (закрыт 2026-09-09)

Реализованы Core contract `background-execution/v1`, additive schema v103,
bounded queues/waits/wakeups/attempt history, restart reconciliation,
generation-fenced wake transitions, authenticated IPC 262/107, generated
Electron bindings, deterministic OneShot/Interval/Cron fire polling и
Core-owned redacted projection без отдельной вкладки renderer. Существующие automation,
workflow, agent, goal, human-work и remote-task owners не дублируются.
Локальные тесты, сборки, линтеры и smoke/E2E в исходном task snapshot не
запускались; эта запись не является текущим CI evidence.

## Plan 133 — Built-in Deterministic Developer Utilities (закрыт 2026-09-09)

Core ToolRegistry получил 9 отдельных stateless utility IDs с typed bounded
manifest schemas: Base64, SHA-256/SHA-512, JSON format/minify, UUID v4,
secure token и text case conversion. Реализация находится в
`crates/tool-runtime/src/developer_utilities.rs`; она не читает workspace, не
использует shell/network/model и не создаёт отдельное storage. Common registry
dispatch сохраняет permission, receipt, cancellation, timeout, event и
adaptive catalog boundaries; deterministic and oversized/invalid-input
contracts покрыты исходными unit tests.

Поскольку checkout зафиксирован без push, live CI для commit недоступен.
Локальные tests/builds/linters/smoke/E2E не запускались по ограничению Романа;
выполнены только разрешённые статический анализ и `git diff --check`.

## Plan 134 — Host Resource Telemetry & Pressure Guard (закрыт 2026-09-09)

Core получил `host_resource_telemetry` contract и bounded in-memory ring
(`MAX_HISTORY=120`) для validated CPU, available-memory и storage-free
metrics. `MetricStatus` различает unavailable/unsupported/stale/invalid
состояния, а `PressurePolicy` детерминированно вычисляет Unknown/Normal/
Elevated/High/Critical с conservative fail-closed поведением. Service wired в
`TaskCoordinator::record_host_resource_snapshot`; отдельная SQLite authority,
network telemetry, shell polling и renderer-owned pressure не добавлены.

Локальные tests/builds/linters/smoke/E2E в исходном task snapshot не
запускались; эта запись не является текущим CI evidence.

## Plan 131 — Unified Context Namespace (закрыт 2026-09-09)

Core реализует bounded metadata-only namespace поверх ссылок на существующие
owners. Schema v102 хранит node/projection/view/trace/idempotency metadata;
stale, corrupt, unauthorized и budget-exhausted paths fail closed. Retrieval
проверяет immutable view, sensitivity, roots, depth, quotas, explicit refs и
stable ordering, а trace сохраняет только typed selection metadata.

Authenticated IPC — command 261/event 106. Electron Context Namespace Explorer
не представлен отдельной вкладкой; Core сохраняет read-only redacted projection.
`ContextDetailResolver` остаётся versioned
adapter boundary: в текущем checkout detail явно имеет
`projection_generation_failed/detail_resolver_unavailable`; успешный raw
detail не создаётся. Установленный клиент не запускался и не изменялся.
Полный каталог, блокирующие и опциональные зависимости находятся в
[`plans/README.md`](plans/README.md), исполняемый порядок — в
[`development-plan.md`](development-plan.md).

## Plan 127 — Remote Client Control Plane (MVP закрыт 2026-09-09)

Добавлен `evohime-remote` с versioned bounded frame/device/availability
контрактом, content hash и sequence replay guard. Core boundary
`remote_client_control_plane` без deployable relay остаётся `Unavailable` или
`offline`: он не открывает socket, не читает SQLite и не получает authority.
Android APK, relay service и server installer отсутствуют в checkout и имеют
явный статус `unavailable`; этот deployment gate не скрывается repository MVP.

## Plan 128 — Local Inference Scheduler (MVP закрыт 2026-09-09)

Добавлен Core-owned typed scheduler contract с revision/hash/status/priority и
fail-closed admission. Поскольку versioned inference-stream adapter отсутствует,
runtime execution, worker queue и measured scheduling остаются
`unavailable`; metadata-only contract не объявляет локальный inference рабочим.

## Plan 129 — Confidence-Gated Model Cascade (MVP закрыт 2026-09-09)

Добавлен bounded Core policy contract с threshold/revision/hash и fail-closed
decision. Existing Model Gateway остаётся routing owner; без versioned
confidence producer или eligible route cascade имеет `Unavailable`/`NeedsReview`.

## Plan 130 — Task Ownership & Lease Fencing (MVP закрыт 2026-09-09)

Добавлен общий Core fencing contract поверх существующих lease owners. Проверки
owner/generation/deadline возвращают fail-closed decision; новая authority и
новая durable таблица не добавлялись.

## Как поддерживать этот документ

Обновляйте дату и этот файл только по фактам из кода, тестов и release evidence.
Контракт завершённого плана переносится сюда и в доменный файл `docs/architecture/`, а сам
временный plan-комплект удаляется. Историю и гипотезы не добавляйте в раздел
текущего состояния.

## Plan 120 — Grounded Research Workspace (закрыт 2026-09-09)

В checkout присутствуют typed Core-контракты source revision, evidence locator,
session, citation, artifact и delta; additive migration 95 устанавливает
metadata-only storage. Legacy fetch сохранён как adapter, bounded session runner
подключён к Core actor, network policy, cancellation и startup recovery. IPC
использует authenticated registry transport, а `ResearchWorkspacePanel`
отображает только ограниченную проекцию. Артефакты проверяются по revision/
evidence lineage и продвигаются через существующий Artifact Handoff registry.

## Plan 121 — Local Model Performance Calibration (закрыт 2026-09-09)

Добавлены Core contracts exact calibration identity, bounded samples и
deterministic aggregation, SQLite schema 96 для session/profile metadata,
verified-runtime admission и Electron projection. Текущий runtime boundary не
предоставляет inference-stream adapter, поэтому подтверждённое состояние —
typed `unavailable_adapter`; measured profile и routing signal не создаются
без такого adapter.

## Plan 178 — Core-Owned Local Model Adaptation (implemented and released)

В working tree реализован versioned GGUF adaptation pipeline для Windows CPU:
explicit install pinned llama.cpp `b10981`, metadata-only durable jobs, fresh
resource admission и SQLite disk reservations, FIFO retry из durable-background
poll loop, Supervisor Job Object quantizer/runtime, output validation,
streamed local inference, real benchmark, explicit approval-gated promotion и
restart/publication recovery. Источник — только уже managed GGUF F16/F32;
targets — `Q4_K_M`, `Q5_K_M`, `Q8_0`; VRAM/accelerator fit остаётся unknown.

Реализация и requirement-by-requirement source audit завершены; `git diff --check`
проходит. Локальные tests/builds не запускались по workflow реализации numbered
plans. Windows CI и публикации завершены: Core `0.0.000380` подтверждён
успешным workflow `36254214711` на SHA
`279689476a283fac3b9e6beddadd09f97bfee318`; supervisor `0.0.000046`, shell-host
`0.0.000109` и UI bundle `0.0.000122` имеют опубликованные артефакты после
успешных module workflows. Совместимый manifest workflow `36255965206` прошёл
и ссылается на текущий SHA и эти версии. Подробные ссылки и release hashes — в
[`release-evidence.md`](release-evidence.md#core-owned-local-model-adaptation-v1-2026-09-26-текущая-задача).

## Plan 122 — Verification Evidence Ledger (закрыт 2026-09-09)

Добавлены content fingerprint, typed verification evidence/status/readiness
contract, fail-closed evaluator, SQLite schema 97 и Core journal persistence.
Существующий snapshot verifier не расширялся до новой authority; полноценный
process runner и downstream consumer adapters остаются typed unavailable.

## Plan 123 — Content-Aware Context Compression (закрыт 2026-09-09)

Добавлены typed content classification/loss/recovery contracts, deterministic
bounded compactor, schema 98 metadata и projection-only diagnostics. Existing
Context Budget/Ledger и ArtifactStore остаются authoritative; protected
diagnostic lines выбирают fallback, а renderer не получает recovery authority.

## Plan 135 — Code Review Lane (закрыт 2026-09-09)

Core владеет diff-bound target identity для workspace changesets, agent git changesets, task worktrees, commit ranges и remote PR metadata. Контракт хранит immutable target/content hashes, bounded changed paths, typed findings, coverage и fail-closed verdict. Storage v104 сохраняет только bounded metadata в транзакционных revision rows, проверяет idempotency/optimistic revision и не принимает secrets, prompts или raw logs.

Команды `save`, `get`, `reconcile` и `interrupt` проходят Core coordinator и journal/replay path; interrupted/partial/unknown coverage не становится `Clean`, re-review сопоставляет findings по fingerprint и помечает отсутствующие open findings stale. Authenticated IPC command 263 и Electron generated bindings дают metadata-only projection; renderer не владеет storage, target identity, verdict или policy.

## Plan 136 — Evidence-Preserving Static Analysis Packs (закрыт 2026-09-09)

Добавлен Core-owned bounded registry pack/rule metadata с trust state,
evidence class, rollout modes, analyzer identity, coverage, findings,
immutable baseline/adoption/delta contract. SQLite schema v105 хранит только
bounded JSON revisions и idempotency metadata. Analyzer execution не
подменяется metadata record: untrusted packs не enforce-ятся, unsupported или
partial coverage не считается clean, а Code Diagnostics, Verification Ledger и
Code Review Lane сохраняют свои authorities. IPC 264/109 и Electron дают
только redacted metadata projection.

## Plan 138 — Skill Source & Update Lifecycle (закрыт 2026-09-09)

Добавлены Core provenance/source и installed-revision contracts с различением
bundled/managed/vendored/workspace/imported modes, trust/update/divergence
state и exact runtime identity. Schema v107 хранит metadata-only revisions;
проверка update возвращает explicit review для divergence и не перезаписывает
локальные skill bytes. Existing Skill Registry, trust pipeline и workspace
mutation остаются owners. IPC 266/111 и Electron проецируют только metadata.

## Plan 137 — Agent Context Loadouts (закрыт 2026-09-09)

Добавлен versioned Core profile/binding/snapshot contract для разрешённых
context assets с bounded entries, exact/latest revision policies,
requiredness, usage mode и fail-closed health. SQLite schema v106 хранит
metadata-only profile revisions с idempotency; source stores, ACL и Context
Namespace остаются владельцами содержания и разрешений. IPC 265/110 и
Electron дают только projection, без raw memory/knowledge/skill payloads.

## Plan 139 — Kernel Capability Facade (закрыт 2026-09-09)

Добавлен Core snapshot-bound facade для typed capability descriptors, calls и
handles: exact snapshot/capability/version проверяются Core, недоступная
capability возвращает `Unavailable`. Existing Tool/Workflow/Child/Context/
Analysis Kernel и policy owners не дублируются. Schema v108 хранит только
bounded facade metadata; IPC 267/112 и Electron остаются projection-only.
## Plan 140 — Authorized Security Assessment Lane (закрыт 2026-09-09)

Core владеет bounded scope/authorization/finding lifecycle с immutable hash и
revision-aware SQLite storage (schema v109). Запуск требует действующей
authorization, policy hash, scope bounds и evidence reference; expired,
denied, revoked, stale и unknown состояния дают non-success. Реализация
metadata-only и не является scanner/executor: эффекты остаются у существующих
policy, approval, provenance и tool owners. Authenticated IPC command 268 и
event 113 проецируют в Electron только redacted metadata.
## Plan 141 — Runtime Service Graph (закрыт 2026-09-09)

Добавлен Core-owned bounded graph contract с lifecycle, immutable revision и
canonical hash. Schema v110 хранит только metadata и idempotency key;
`save/get/pin` проходят через Core, а pin закрепляет active revision без
исполнения node. Authenticated IPC command 269/event 114 и Electron panel
показывают только redacted projection; второй scheduler, permission system,
внешний service и renderer authority не добавлены. Локальные tests, builds,
linters, smoke/E2E в исходном task snapshot не запускались; эта запись не
является текущим CI evidence.

## Plan 142 — Agent Program Optimizer (закрыт 2026-09-09)

Добавлен Core-owned bounded optimizer contract с immutable revision/hash,
deterministic metadata-only score и durable run pin. Schema v111 хранит только
program metadata, idempotency и pin; optimizer не исполняет шаги и не создаёт
новый scheduler/gateway. Authenticated IPC command 270/event 115 и Electron
panel дают redacted projection. Локальные tests, builds, linters, smoke/E2E в
исходном task snapshot не запускались; эта запись не является текущим CI evidence.

## Plan 145 — Git Remote Publication Protocol (закрыт 2026-09-09)

Добавлен bounded Core-owned publication intent с schema v113,
revision/idempotency storage и redacted IPC 272/117. Внешний Git transport,
credentials и push не реализованы: результат остаётся typed
`transport_unavailable`, effect owner — существующий Git/change-set subsystem.
Локальные tests, builds, linters, smoke/E2E в исходном task snapshot не
запускались; эта запись не является текущим CI evidence.

## Plan 143 — Project Knowledge Notebook (закрыт 2026-09-09)

Добавлен Core-owned metadata-only notebook с bounded note references,
immutable revision/hash, schema v112, idempotency и durable active-run pin.
Raw note body, secrets и knowledge authority не переносятся в новый слой.
Authenticated IPC command 271/event 116 и Electron panel дают только
redacted projection. Локальные tests, builds, linters, smoke/E2E в исходном task
snapshot не запускались; эта запись не является текущим CI evidence.

## Plan 146 — Voice Input & Dictation (закрыт 2026-09-09)

Добавлен Core-owned dictation profile с schema v114, immutable revision/hash,
idempotent metadata storage и typed `unavailable` availability. Raw audio и
transcript не сохраняются и не проецируются; authenticated IPC 273/118 и
Electron panel остаются metadata-only. Локальные tests, builds, linters,
smoke/E2E в исходном task snapshot не запускались; эта запись не является
текущим CI evidence.

## Plan 168 — Hardware Fit Evidence Catalog (закрыт 2026-09-14)

Текущий checkout содержит Core contract/matching/admission, SQLite schema v168,
revision-fenced metadata storage, authenticated IPC 276/121 и bounded Electron
projection. Core unit tests (5) и storage regressions (2 + migration) прошли; protocol check,
TypeScript typecheck и `cargo check -p evohime-core --locked` прошли. Electron
В исходном task snapshot Electron unit test был недоступен из-за Node 20;
проект требует Node 22 LTS.
Stage-файлы плана удалены после переноса контракта в `docs/architecture/`.
Exact-commit CI успешен для `0ebdde23`: module router `34878668073`, Core
`34878724254`, UI/shell-host предыдущего task commit `34876365464`/`34876370453`,
compatible release manifest `34881572843`; clippy, tests, release build и
module publication прошли.

## Plan 169 — Agent Client Protocol Bridge (закрыт 2026-09-14)

В checkout уже добавлены typed ACP protocol/auth/backend contracts, bounded
JSON-RPC validation, capability hash snapshot, ACP session state transitions,
schema migration v169 и additive authenticated IPC 277/122. Existing
`EvoHimeV1` preset остаётся обратно совместимым; Electron показывает только
redacted ACP metadata. Локально прошли ACP contract 7/7, migration/storage
полный набор 388/388, clippy, format, protocol check, TypeScript typecheck и
diff-check; в исходном task snapshot Electron unit test был недоступен из-за
Node 20 вместо Node 22. Полный
Core lib-набор дал 898/903: пять старых Linux receipt-key IPC tests получили
`UnsupportedPlatform`, что не относится к ACP и проверяется Windows CI.
После исправления идемпотентности миграции v169 task commit `e65b9da7`
подтверждён module router `34890711685`, Core module `34890773504`
(Windows tests, clippy, release build и publication) и compatible release
manifest `34893277334`.

## Plan 147 — Offline Experience Consolidation Cycle (закрыт 2026-09-09)

Добавлен bounded Core cycle с schema v115, revision/idempotency storage и
offline metadata-only evaluation. External effects, raw experience,
transcripts и secrets не сохраняются; authenticated IPC 274/119 и Electron
panel проецируют только redacted state. Локальные tests, builds, linters,
smoke/E2E в исходном task snapshot не запускались; эта запись не является
текущим CI evidence.

## Plan 170 — Multi-Reviewer Ensemble & Adjudication (закрыт 2026-09-14)

Добавлен Core-owned bounded ensemble contract: immutable profile/snapshot/run,
independence metadata, normalized candidates, conservative clusters,
metadata-only adjudication/completion projection и proof-gated verdicts без
majority authority. SQLite schema v170 хранит только bounded JSON metadata;
run revision и cancel fenced, а existing review/model lanes остаются владельцами
исполнения и findings. Добавлены authenticated IPC command 278/event 123,
Electron settings panel и protocol types. Локально прошли `cargo check`,
Core clippy, storage lib tests 391/391, protocol generation/check,
TypeScript typecheck и `git diff --check`; Electron unit tests требуют Node 22
и в текущем Node 20 окружении не запускались. Exact-commit CI для follow-up
`e64eff14` успешен: Core `34901485643` (Windows tests, clippy, release build и
publication), module router `34901436796`, compatible release manifest
`34904053471`.

## Plan 171 — Language Intelligence Runtime (закрыт 2026-09-15)

Добавлен Core-owned bounded language-intelligence contract для descriptor,
session, document/query snapshot, semantic result и WorkspaceEdit proposal.
Raw LSP JSON-RPC, untrusted executable paths и автоматическое применение edit
не разрешены; lifecycle/provenance/freshness остаются Core/supervisor/policy
границами. SQLite schema v171 использует metadata-only storage с revision
fence; authenticated IPC 279/event 124 и Electron Settings projection
показывают только bounded status/provenance. Локально прошли Core check/clippy,
focused Core 2/2 и storage 1/1, protocol check, TypeScript typecheck и
diff-check.
Exact-commit CI для `ed879822` успешен: Core `34905875176`, shell-host
`34905873117`, UI bundle `34905877063`, module router `34905820570` и
compatible release manifest `34908038913`.

## Plan 172 — Self-healing updater и recovery (закрыт 2026-09-15)

Updater получает bounded versioned recovery journal в `update-state/recovery.json`,
persistent `updater-fallback.exe`, headless `--self-test`/launch preflight,
fail-closed PE/size/SHA validation и redacted recovery projection в status/UI.
Встроенный transaction engine сохраняет rollback; новый executable/module или
web-runtime не добавляются. Локально прошли updater tests, clippy, Electron
typecheck, protocol check и `git diff --check`. Follow-up `a1561ba6` добавил
fallback hash validation, bounded download retry, updater UI crash-loop guard
и package recovery-slot smoke. Exact-commit CI PASS: updater `34910315890`,
UI bundle `34910317294`, shell-host `34910314115`, module router `34910263599`,
compatible release manifest `34910682285`.
Полный Windows workflow `34912288572` также завершён успешно: real-Core IPC
E2E, Electron bundles и bundle security, native package, acceptance matrix,
единственный installer, install/upgrade, rollback, staged rebuild,
выборочный UI apply и публикация прошли без ошибок.
Текущее окно `updater\EvoHimeUpdater.exe` приведено к минималистичной
вертикальной компоновке: остаются логотип, центральный статус, краткое
сообщение и единая progress bar. Если при запуске обнаружены module releases,
launch gate автоматически запускает их применение; отдельные действия
«обновить» и «запустить текущую версию» из окна удалены.

После воспроизведения отказа Windows при замене Electron DLL transaction worker
усилен: перед tree-transaction он проверяет на запись все существующие файлы
установки, а операции копирования и отката повторяются до 120 секунд. Узкий
локальный прогон `evohime-updater` прошёл полностью (33 библиотечных и 3
бинарных теста); установленный клиент для проверки не изменялся. Для доставки
этого исправления без пересборки installer добавлен двухфазный bootstrap:
compatibility manifest сначала требует новый updater, после чего update-agent
сам применяет остальные модули без запуска установленного transaction worker.
Дополнительно выборочный native apply теперь получает PID текущей оболочки и
перед backup ждёт её завершения и освобождения всего Electron-дерева; основное
packaged-приложение также корректно закрывается при запуске module update.
После успешной замены transaction worker передаёт новой оболочке внутренний
маркер post-update launch: она пропускает только рекурсивный launch gate,
поднимает Core и пишет health marker, после чего обычные периодические проверки
обновлений продолжаются. Standalone updater также показывает статический
bootstrap-экран до загрузки React и пишет ошибки загрузки renderer/preload в
shell-main.jsonl, поэтому окно больше не выглядит бесконечно пустым при сбое
пакетированного интерфейса.

## Plan 179 — Core-owned Prompt Strategy Profiles v1

Checkout implementation adds schema v179 immutable strategy metadata, deterministic capability/evidence-aware resolution, exact per-dispatch snapshots and recovery, seven bounded composition types, strategy-aware benchmark identity, authenticated Core operations, guided recipe pinning, and a metadata-only Electron settings panel. Raw prompt and example bodies stay out of registry/provenance projections; generic task/context events carry omission markers. Implementation commit `cbe5a595fb68c3162c9790bced2edfe1a5a92a66` is pushed to `main`; its Core tests, lint, release build and publication, Rust documentation/doctests, module router and compatible manifest workflows all passed. UI bundle tests/build/publication passed at `fec4ff3857d219574503ca320c855bf07af3b6b1`; no UI bundle source files changed between that commit and the implementation SHA.

## Plan 189 — GitHub Public Repository Integration v1 (закрыт 2026-09-27)

Settings «Интеграции» теперь хранит до 50 публичных GitHub `owner/repo`
идентификаторов в Core SQLite (schema v180). По явному выбору/обновлению Core
получает сводку репозитория, до 10 issues и до 10 pull requests; private repos,
credentials и write actions не поддерживаются. Внешний запрос — только
anonymous HTTPS GET к `api.github.com`, с redirect запретом, ответом не более
512 KiB и общим timeout 25 секунд. Открытие Settings и добавление записи сами
не запускают сеть. Добавлены migration/store, Core API contracts и mock-based
tests, а также renderer regression test. Локальные tests/build/typecheck и
visual preview не запускались; exact-commit CI для checkout не доступен до
push, поэтому implementation correctness остаётся pending CI.

## Plan 197 — Изолированные сессии чатов (закрыт 2026-11-20)

Каждый чат выполняется как независимая логическая сессия внутри одного процесса
Core: `ModelGateway` хранит пул всех настроенных профилей провайдеров
(`MODEL_ADDITIONAL_ROUTES_JSON`, `ProviderRouteKey`), `CoreCommand::StartTask` и
`ToolAgent` фиксируют неизменяемый `SessionBinding` (`provider`, `profile_id`,
`model`, `permission_mode`, `isolation_mode`) на уровне запуска, `PermissionMode`
изолируется через per-run `session_id` с очисткой при завершении, `ModelCatalog`
разрешает маршрут по `(provider, profile_id)` с изоляцией `ProviderCatalogCache`,
а `chat_worktree` обеспечивает опциональный `git worktree` вне дерева исходников
с recovery осиротевших worktree. В Electron `provider.select` больше не вызывает
`restartCore()`, `chats.json` аддитивно хранит `session?: ChatSessionSettings`,
и пикеры композера привязаны к активному `chatId`.

Локально прошли фокусные проверки: `evohime-model-gateway` (3 теста на
`resolve_route` и `route_pin`), `evohime-core` (`session_binding_*` — 3 теста,
`chat_worktree` — 3 теста, `model_catalog_parallel_routes_do_not_pollute_cache`
— 1 тест), Electron `npm run check:protocol`, `npm run typecheck`, `vitest`
(`shell-bridge.test.ts`, `provider-store.test.ts`, `chat-store.test.ts` — 121
тест), `git diff --check`. Последующий baseline `0a853f88` прошёл Core, UI
bundle, shell-host, CLI, compatible manifest и остальные module release gates;
исторические workflow/run IDs записаны в `release-evidence.md`.

## Plans 199, 200, 201 — Архипелаг архитектуры, сотовая симуляция и разделение Core/Hive (закрыты 2026-11-27)

- **План 199:** read-only сканер архитектуры (`HiveCityMapSnapshot`, `GetCityMap` на control pipe Улья) в `evohime-hive-daemon` и прямой клиент `hive-daemon-client.ts` в Electron main.
- **План 200:** единый 2D Canvas в `HiveCityScene.tsx` (3D-зависимости `three` и `@react-three/fiber` удалены), `HoneycombEngine` (Кольцо 0 Цитадель Королевы с 1–6 выходами, Кольцо 1 сектора по 3 агента одной роли, Кольца 2+ модули проекта), dev-стенд `hive-studio`.
- **План 201:** прямая зависимость `evohime-core -> evohime-hive` полностью удалена из `crates/evohime-core/Cargo.toml` и `crates/evohime-core/src/lib.rs`; единственная общая точка — `evohime-hive-contract`. UI читает состояние Улья напрямую из `evohime-hive-daemon`.
- Зелёные CI-прогоны (`2026-11-26`) зафиксированы в [`release-evidence.md`](release-evidence.md); временные файлы `docs/plans/199-*.md`, `200-*.md`, `201-*.md` удалены.

## Plan 202 — Микроядерная декомпозиция Core и изолированные модули-сервисы (закрыт 2026-11-27)

- Создан общий контракт модулей-сервисов `crates/evohime-service-contract` (`ServiceHandler`, `dispatch_request`, `serve_stdio`, bounded frames) и реестр с автообнаружением в `crates/evohime-core/src/module_registry.rs`.
- Создан единый реестр 26 модулей `modules.manifest.json`, валидатор `scripts/check-modules-manifest.ps1` и пакет декларативных данных `core-assets` (`assets/core-assets/manifest.json`, `crates/evohime-core/src/core_assets.rs`, `.github/workflows/core-assets.yml`).
- Выделены 12 изолированных Rust-сервисов без зависимости от `evohime-core`: `evals` (`evohime-evals-service`), `media-voice`, `research`, `remote-a2a` (`evohime-remote`), `ambient`, `computer-use`, `workflow-engine` (`evohime-workflow`), `rag-memory`, `tools-workspace`, `tools-exec`, `model-adapters`, `model-router`; для ключевых сервисов реализованы рабочие обработчики (`parse_embedded_tool_calls`, `fs.read`, `fs.patch`, `fs.list`, `fs.search`, `git.status`, `git.diff`, `shell.execute`, `rag.search`, `workflow.list`, `evals.run_benchmark`, `model_router.select_route`) и автообнаружение/подгрузка промпта при старте `evohime-core`.
- Обновлены `evohime-updater` (`SELECTABLE_COMPONENTS`, `is_isolated_service_restart`), `evohime-update-agent` (все 24 модуля, `extract_core_assets`, обновление `service:*` без закрытия окна), `evohime-supervisor` (`service_pool.rs`), `scripts/publish-compatible-manifest.ps1`, `module-router.yml`, `compatible-manifest.yml` и русские названия в `desktop/evohime-electron/src/shared/updater.ts`.
- Канал ядро↔сервис аутентифицирован: HMAC-SHA256-рукопожатие `Authenticate` с одноразовым секретом сессии, передаваемым дочернему процессу через окружение (`EVOHIME_SERVICE_SESSION_SECRET`), constant-time сравнение proof, отказ до рукопожатия — `PermissionDenied`; при неудаче ребёнок перезапускается с новым секретом. Реализация — `crates/evohime-service-contract/src/auth.rs` + гейтинг `serve_stream`, клиент — `StdioProcessTransport`.
- Точечный hot-restart замкнут: `evohime-update-agent` перед применением изолированных обновлений останавливает только процессы обновляемых сервисов (`evohime_updater::terminate_service_processes`, Toolhelp32, с защитным белым списком), транзакция заменяет их `.exe`, ядро лениво перезапускает сервисы с новым бинарником. `evohime-supervisor` отслеживает процессы сервисов и завершает сервис с заменённым на диске бинарником (прерванное обновление) — точечно, одним процессом за скан, с событием `service_hot_restart`.
- Канонический контракт направления перенесён в [`architecture/core-services.md`](architecture/core-services.md); файлы `docs/plans/202-*.md` удалены. Фактический перенос оставшейся бизнес-логики и очистка ядра продолжаются по плану 203; финальная CI-верификация всех 26 модулей выполняется при следующем push.

## Plan 203 — Перенос вызовов в сервисы и очистка микроядра (активен на 2026-12-04)

- Волна 1 (`computer-use`, `research`, `media-voice`, `ambient`) завершена полностью (2026-11-28): `ambient.rs` удалён и разобран на `ambient_policy_store.rs`/`ambient_registry.rs`/`core_journal_ambient.rs`, общие ambient-типы и time-хелперы переехали в `evohime-listener-contract`, `proposal_record` — в `evohime-local-storage`; провайдерский вызов генерации изображений переехал в `evohime-media-voice` (capability `media.generate_image`), в ядре остались durable-состояние заявки и публикация артефактов. Волна 2 (`evals`, `analysis-worker`, `verifier`, `hive`) реализована по существу; поэтапные статусы — в `docs/plans/203-1*.md` и `203-2*.md`.
- Исправлена передача изображений ядро↔`media-voice` (2026-11-29): кадр сервисного контракта ограничен `1 МиБ`, а допустимое изображение — `8 МиБ` (до четырёх в ответе), поэтому base64 внутри JSON не проходил лимит и любая картинка крупнее ~750 КБ падала с `provider_outcome_unknown` / `input_decode_failed`. Байты в обе стороны теперь идут через модуль `evohime-service-contract::spool`: ядро создаёт одноразовый каталог с owner-only DACL (`%LOCALAPPDATA%\EvoHime\runtime\media-spool`), передаёт `SpoolBlobRef { name, bytes, sha256 }`, сервис читает входы и пишет проверенный результат туда же. Протокол согласуется по наличию `spool_dir` в объявленной схеме возможности, поэтому обновление одного модуля не ломает другой: старый сервис получает base64 в кадре. Регрессию ловят `crates/evohime-media-voice/tests/frame_boundary.rs` (реальный `encode_frame`/`decode_frame` с payload больше кадра) и Core-тесты `oversized_input_image_crosses_the_service_frame_through_the_spool` и `legacy_service_without_spool_still_generates`; брошенные каталоги подчищает `prune_media_spool` при старте Core.
- Рецензирование и правка планов исполняются внешним процессом `evohime-verify.exe --serve` (`verifier.plan_review_run`, `verifier.plan_revision_run` через `ModuleRegistry`); ключ провайдера не покидает окружение сервиса.
- Детерминированный набор оценок перенесён из ядра в CLI-крейт `evohime-eval`; контракты ядра (`doctor`, `memory_domain`, `workflow_runner`, `workflow_registry`, `workflow_runtime`, `workflow_templates`) подняты до публичного API с документацией.
- Волны 3–4 (`workspace_rag*`, запуск workflow/runtime, `local_model_*`, `free_provider_reliability_routing`, зачистка `Cargo.toml`) остаются незавершёнными. 2026-11-30 детерминированное решение ежедневного automation-слота вынесено в capability `workflow.schedule_decide` сервиса `evohime-workflow`; Core сохраняет владение SQLite/CAS cursor и запуском задач. Этап 203.5 завершён 2026-12-01: исполнение workflow-узлов и child-делегирование переведены на процессное делегирование — `CoreNodeAdapter` перед исполнением tool/mcp/integration/context/research/child узла запрашивает у сервиса `evohime-workflow` bounded план (`workflow.node_execute_plan` / `workflow.child_delegate_plan`), ядро сохраняет permission-check и само исполнение; при недоступности сервиса узел честно помечается typed `workflow_service_unavailable`, а не выдаёт ложный успех. Deterministic-узлы (transform/condition/approval/loop/subgraph), классификация ошибок инструментов и persistence (`EventJournal`, coordinator/чекпойнты в `child_workflow.rs`) остаются в ядре.

## Plan 191 — Tool surface hardening и доставка skills агенту (закрыт 2026-12-01)

- В `crates/tool-runtime` добавлен Core-owned мета-инструмент `skill_load` (`BUILTIN_TOOL_COUNT = 97`, `ToolRiskLevel::None`, явная JSON-схема с `additionalProperties: false`) и unit-тест `all_registered_builtin_schemas_are_valid_explicit_and_action_free`, подтверждающий отсутствие заглушек схем и дискриминаторов `action` для всех встроенных инструментов.
- В `crates/evohime-core/src/adaptive_tool_catalog.rs` алфавитный fallback заменён на курируемый `CURATED_FALLBACK_CORE_SET` (пересечённый с авторизованной проекцией), добавлен `select_deterministic_cached` с bounded `SelectionCache` и подключён в `ToolAgent` (`core_agent.rs`, `core_agent_tool_setup.rs`, `core_agent_execution.rs`, `hive_delegation.rs`) с фиксацией `cache_hit` в trace.
- В `crates/evohime-core/src/core_prelude.rs` системный промпт агента переведён на версионируемый `SystemPromptProfile` (`agent-system-prompt/v1`, декларативная таблица `STATIC_PROMPT_SECTIONS`, `sha256`-хеш в `task.system_prompt_profile` trace), снято противоречие между правилом «один инструмент за ответ» и fan-out, расширен `catalog_preflight_input` для мета-инструментов.
- В `crates/evohime-core/src/skill_registry.rs`, `core_agent_execution.rs` и `core_coordinator_tasks.rs` реализована доставка trusted skills агенту: metadata-only discovery (`discover_model_skills`, `format_model_skill_section`), прогрессивная загрузка тела через `skill_load` (`load_for_agent` с grant-пересечением, trust/secret/size bounds и durable trace `skill.loaded` без тела) и заполнение `skill_context` в task bridge (`to_task_skill_context`).
- Обновлены `release-versions/core.txt` (`0.0.000598`), `release-notes/core.md` и канонические документы [`architecture/capabilities.md`](architecture/capabilities.md), [`architecture/context-knowledge.md`](architecture/context-knowledge.md), [`release-evidence.md`](release-evidence.md); временные файлы `docs/plans/191-*.md` удалены. Полный CI-прогон и публикация модуля `core` выполняются после push.

## Plan 207 — Стеклянный интерфейс оболочки (закрыт 2026-12-02)

- В `desktop/evohime-electron/src/main/window.ts` на Windows 11 (`build >= 22000`) включён `backgroundMaterial: 'acrylic'` с прозрачным `backgroundColor: '#00000000'`; на Windows 10 и других платформах сохранён сплошной фон с синхронизацией системной темы.
- В `desktop/evohime-electron/src/renderer/src/styles.css` базовые токены тем (`--bg`, `--bg-raised`, `--bg-sunken`) переведены на полупрозрачность `rgb(... / a)`, добавлен декоративный слой `.shell::before` с четырьмя токенизированными пятнами aurora (`--aurora-1..4`, смягчёнными в светлой теме), а основные панели, всплывающие меню, модалки, карточки, «небо» сцены Улья и окно апдейтера переведены на полупрозрачные поверхности с `backdrop-filter`.
- Контракт стиля перенесён в [`architecture/shell-ui.md`](architecture/shell-ui.md), CI-свидетельства зафиксированы в [`release-evidence.md`](release-evidence.md), временные файлы `docs/plans/207-*.md` удалены.

## Plan 206 — Королева на каждый проект (закрыт 2026-12-02)

- Каждый зарегистрированный проект в `HiveSettings::projects` получил собственный мир Улья со стабильным `project_id`, собственной Королевой (`hive_world && agent_depth == 0 && task.project_id == queen.project_id`), отдельными допусками (`allow_self_tools`, `allow_autonomous_pulse`), независимым циклом Pulse/Survey, пер-проектными счётчиками в `HiveStateSnapshot`, drain при удалении и отображением по проектам в `HiveDashboard`.
- Специальная настройка `eva_workspace_path` и разделение на «основной»/«остальные» проекты удалены насквозь с автоматической миграцией legacy-настроек; все проекты равнозначны.
- Контракт отражён в [`architecture/hive.md`](architecture/hive.md) и [`hive-architecture.md`](hive-architecture.md), зелёные CI-прогоны зафиксированы в [`release-evidence.md`](release-evidence.md), временные файлы `docs/plans/206-*.md` удалены.

### Android: системный голосовой помощник

Системная панель `EvaAssistantSession` больше не запускает MainActivity при распознавании. Она использует `AssistantConversation` в основном процессе приложения, существующий `NativeBridge.chat`, TLS verifier, выбранные настройки модели и тот же durable journal. Отдельная постоянная личная conversation identity не меняет выбранный проект, не создаёт чат при каждом вызове и не получает GitHub credentials или права публикации. История открывается только явной кнопкой; повтор использует тот же turn id. Один глобальный native CHAT_LOCK по-прежнему защищает выполнение от конкурирующих запросов. При занятости запрос остаётся в панели для явного повтора. Скрытие панели прекращает микрофон и TTS, но не отменяет уже принятый запрос; повторное открытие в том же процессе показывает его состояние. Ответ озвучивается после завершения, длинный текст разбивается на допустимые для Android TTS фрагменты. Микрофон для следующего вопроса включается по действию пользователя.

Android 0.0.115: опциональный непрерывный разговор автоматически включает микрофон только в открытой панели после успешного окончания TTS. Скрытие панели отменяет отложенный старт, останавливает микрофон и озвучивание. Ошибка распознавания или запроса требует явного действия. Повторное прослушивание не вызывает модель. Один ограниченный pending intent (turn id и текст, без ключей/разрешений/ответа) сохраняется до отправки и удаляется после успешного ответа. После смерти процесса восстановление предлагает явный повтор того же turn id или удаление локального pending intent; уже принятый запрос остаётся в журнале Core, автоматического replay нет. История личного помощника не наследует GitHub сессию даже при отправке текста из MainActivity. Состояние инструментов отображается по фактическим mobile progress events.

Android 0.0.116: отдельный профиль помощника (провайдер, ID модели, reasoning effort) по умолчанию наследует основной чат; явный выбор использует существующие ProviderSecret и NativeBridge.modelCatalog без смены модели чата. Язык распознавания выбирается независимо. Прямые команды открытия используют общий voice.command_parse по разрешению voice.input. Android открывает фиксированные системные экраны или единственное launcher activity с точным совпадением локального названия; не использует QUERY_ALL_PACKAGES, не запускает произвольный URI или intent модели, не изменяет настройки и не отправляет распознанную локальную команду провайдеру. Неоднозначные названия и заблокированное устройство не запускают приложение. Локальные команды не сохраняются как модельные запросы и не повторяются автоматически. Отдельная кнопка открывает настройки помощника.

Android 0.0.117: отдельная ограниченная грамматика Android-команд таймера (1–86400 секунд), будильника (24-часовое время), фонарика и громкости мультимедиа. Числа поддерживают цифры и русские числительные до 100; составные длительности идут от часов к секундам. Временные команды передаются в системное приложение часов с EXTRA_SKIP_UI=false, без обещания успешной установки будильника или таймера до действия системы. Фонарик требует явно выданного CAMERA, не открывает камеру для съёмки; камера не обязательна для установки APK. Громкость изменяется только для STREAM_MUSIC и отражает фактически прочитанное значение. Действия выполняются только для прямого пользовательского высказывания в открытой панели и разблокированного устройства, без модели и автоматического повторения. Неуспешная распознанная команда не пересылается провайдеру. Потоковое озвучивание не подключено: portable_agent пока возвращает завершённые ответы, а progress events не содержат стабильных финальных текстовых фрагментов.

Android 0.0.118: TTS инициализируется при открытии видимой панели и переиспользуется между ответами, освобождается при скрытии; остановка речи отдельно от микрофона, отключение автоматического озвучивания с возможностью явного повтора. Короткие фрагменты завершённого ответа предпочитают границы предложений; это не потоковая генерация. Таймауты запуска распознавания, ожидания финальной транскрипции и синтезатора защищают от зависаний, поколение распознавания и идентификатор озвучивания отбрасывают запоздалые callback. Локальный результат сохраняется в едином состоянии панели (без журнала модели или replay действий). Быстрый режим помощника отключал инструменты и публичную сеть для модельного запроса, сохранял профиль, память и отдельный чат; локальные команды работали независимо.

Android 0.0.119: доступ к публичному поиску отделён от быстрого режима. Настройка поиска помощника включена по умолчанию и управляет существующими `research.public_search` / `research.public_open` через native chat, без дополнительного поискового сервиса или ключа. Быстрый режим отключает утилиты разработчика, но не разрешённую публичную сеть; явные поисковые запросы не получают контекст сохранённых личных заметок. Модель должна использовать фактические инструменты и ссылаться на полученные источники; поддержка вызовов инструментов и доступность сети зависят от провайдера и окружения. В панели отображается фактический старт поиска или чтения источника. Локальные команды и запрет наследования авторизованного GitHub остаются без изменений.

Android 0.0.120: модель сама выбирает публичный поиск и чтение источников без словаря фраз. В личном чате и помощнике разрешённая сеть доступна с первого раунда независимо от наличия сохранённых заметок или ошибок их загрузки. Личные заметки доступны по запросу модели через `memory_recall`; публичное исследование выполняется до получения заметок, после чего сетевые вызовы на текущем ходе блокируются ядром. Настройка поиска помощника и изоляция авторизованных GitHub-сессий сохранены. Поддержка вызовов инструментов зависит от модели и провайдера; CI и проверка на устройстве обязательны.

## Computer Use — план 187 (частичная реализация; универсальный scope запланирован)

2026-12-18 уточнён [план 187](plans/187-0-core-windows-native-computer-use.md): универсальное управление разрешёнными приложениями через существующие API/CLI/tools, UIA и визуальный GUI, освоение незнакомых приложений, проверенные навыки, cross-app задачи и совместимые text/free model routes. В исходниках доступны [отдельные действия и снимки выбранного окна](local-observation.md#управление-окном-из-чата). Полный сценарий на установленной Windows ещё не подтверждён.

Windows Core регистрирует `app_inspect` в ToolRegistry с разрешением ShellExecute, как у `app_open`. По PID инструмент запрашивает кандидатов и читает UIA только при одном совпадении в неусечённом списке. В модель возвращаются PID, счётчики, типы элементов, доступность и экранные координаты без подписей и токенов. Core 911 различает UIA Edit и Document, а Computer Use 0.0.13 читает только метаданные фокуса и доступности записи Value/Text Pattern без текста. Неизвестные признаки не считаются подтверждением редактирования. Пропущенные окна и смена процесса до перечисления возможны. Связь с исходным запуском приложения не гарантируется. Проверка в живом чате Windows ещё требуется.

`app_open` возвращает PID запуска также в тексте ответа модели. Его можно передать в `app_inspect`, если приложение сохранило этот процесс и у него одно доступное окно.

Событие `routing.attempt_trace` после успешного ответа содержит выбранный маршрут и тип провайдера, если маршрут удалось сопоставить с настройками.

Сервис получает геометрию мониторов и кандидатов видимых окон через Win32.
Предыдущая реализация Win32 observation прошла CI (d721652). Добавлен
ограниченный UIA control-view sample с проверкой PID, HWND, process start,
геометрии и DPI. Это только наблюдение, не доказательство неизменности
поколения окна. CI ревизии 533d90c подтвердил сборку и тесты модуля
после исправления форматирования. Добавлен service-side UIA Toggle adapter
с одноразовым наблюдением, HMAC-проверкой Core approval и отдельным
readback результата. Перед действием и после readback дополнительно
проверяются принадлежность элемента окну, отсутствие password-предков
и неизменность foreground/focus/cursor. При нарушении после dispatch
возвращается unknown_outcome без retry; новый вариант требует CI и GUI
acceptance. Добавлен независимый known-answer HMAC-тест протокола.
Core сохраняет процесс computer-use между вызовами после первого Invoke.
Проверка доступности не сбрасывает активный сеанс. При ошибке обмена
процесс закрывается без повтора вызова. Для execute_toggle требуется
уже открытый сеанс. Одноразовость и срок действия наблюдения не меняются.
Повторное использование сеанса проверено на уровне логики транспорта,
проверка с реальным окном Windows отложена.

В более поздних опубликованных срезах доступны ограниченные действия выбора
окна, снимок всего выбранного окна для vision-модели, активация, ввод текста
с readback и наведение без клика с проверкой границ. Полное управление Windows
и успешное сохранение документа в исходном живом тесте не подтверждены.
Ограничения, требования к свежему наблюдению, данные, передаваемые модели, и
запреты повторов описаны в [local-observation.md](local-observation.md).


### Android — автономный Улей и параллельные чаты

Мобильный координатор поддерживает явное делегирование через /team и
регулярные задачи Улья. Специалисты используют ограниченные инструменты
чтения; публикацию выполняет лидер в отдельно разрешённой ветке. У каждого
расписания свой провайдер и модель. Core хранит попытки, результаты и
намерения публикации в существующем журнале автоматизации. После прерывания
неизвестный результат публикации требует проверки GitHub, а не повтора записи.
Публикация, независимое подтверждение файлов и состояние CI — отдельные
факты. JobScheduler действует с учётом системных ограничений сети и батареи.

С Android 202 доступны до трёх активных чатов, остальные ожидают слот:
настройки, история, разрешения и отмена относятся к конкретному чату.
Карта Улья показывает наблюдаемые реальные dispatch и состояния, а не
выдуманный прогресс. Android 207 исправляет старт JobScheduler без
`ACCESS_NETWORK_STATE`, permission и холодный запуск подтверждены на
эмуляторе. Android 208 подтверждён CI и сверкой APK: фоновые циклы используют
независимое чтение опубликованного SHA и консервативную проверку CI.
Полный цикл, восстановление после смерти процесса и совокупная работа 8/24
часа требуют отдельной живой приёмки. Не подменять регрессионную проверку
подтверждением длительной эксплуатации.

### План 203.4 — срез локальных моделей (24.12.2026, этап частичный)

Чистые контракты managed-runtime и калибровки перенесены в model-router;
IPC-операции fit/admission/inspect делегированы через существующий реестр.
Core сохраняет права, защищённые эффекты и SQLite. Android сохраняет
совместимые связанные обработчики. Перенос адаптации и инструментальных
эффектов не завершён; используемые зависимости пока сохраняются.
Общее время тёплого CI 11:11 против 12:09 базового; 1285 тестов прошли,
но время релизной компиляции выросло до 9:56, повторная сборка локальных
библиотек сохраняется. Замеры приведены в release-evidence.

Core 915 и Model Router 0.0.21 опубликованы из 28a33d4ee9a647f36b9ec5886e5da0470c677bf1; скачанные артефакты и compatibility 0.0.1209 проверены по размеру и SHA-256. В Core прошли 1277 unit-тестов, у Model Router — 33 unit и 4 doctest. Холодная релизная сборка Core 15:24 после изменения источников зависимости; ускорение не доказано.

### Встроенный браузер / managed browser (24.12.2026, опубликованный срез)

Подключён существующий браузерный backend к общему scoped gateway Core и
панели текущего чата. Разрешены только типизированные операции с актуальной
revision и snapshot refs, права BrowserAccess сохраняются. Встроенный снимок
JPEG доступен только в UI; диагностические записи не содержат снимков или
текста веб-страниц. Рабочий стол не используется. Изолированный браузер
ограничен публичными IPv4 HTTP(S); загрузки, пароли и произвольный CDP
запрещены. / One shared Core session owner; Shell Host 231 опубликован; реальная приёмка сложных задач остаётся открытой. Runtime acceptance remains pending.


### 26.12.2026 — начало плана 209 (кандидат этапа 1)

Добавлены обратно совместимый выбор исполнителя, отдельная модель Codex,
metadata-only storage уникальных назначений, защита от stale/replay переходов
и безопасная опциональная проекция. Реальный backend и UI ещё не активированы;
CI кандидата ожидается. Последний опубликованный Core 944 / Android 225
подтверждён сборками и скачанными артефактами.

### 26.12.2026 — инструкции Королевы и проверка коммита (кандидат)

Редактор инструкции каждого зарегистрированного проекта в Windows-карточке
Улья, защищённое чтение/сохранение Core по revision и идентичности регистрации,
контекст только новой задачи Королевы. Исправлен подтверждённый дефект,
при котором фактический git_commit мог проигнорировать уже требуемые тест
или diff. Полный межролевой контракт остаётся открытым. CI и живая проверка
кандидата ожидаются. В установленном Codex CLI 0.179.0 проверена схема:
изолированный режим динамических инструментов только ephemeral, resume
не подтверждён. На этом этапе исполнение через Codex ещё не включалось.

### 26.12.2026 — Codex в Улье и параллельный аудит

[Проверка Core 950](audit-hive-desktop-session-2026-12-26.md) подтвердила
работу Codex CLI с одним дочерним агентом. В исходниках добавлена пакетная
передача независимых поручений на чтение. При отказе до отправки Core
сообщает предел размера пакета либо недоступность пакетного режима.
Одновременная работа нескольких агентов на устройстве ещё не подтверждена.

В той же сессии Codex получает предел группы до вызова. При лимите меньше
двух пакетный инструмент скрыт. Обычные и пакетные отказы до отправки
учитываются вместе, девятый отказ завершает обработку с ошибкой.
Успешные вызовы учитываются только в общем ограничении числа вызовов.

### Результат выпуска и следующий кандидат (28.12.2026)

Core986 выпущен из `94afc5c824feaf3de8876cd5898677a7a6316ccc`: [CI 52197296759](https://github.com/rkfsociety/EvoHime/actions/runs/52197296759), 1469/1469 модульных и 110/110 интеграционных тестов, 9 связанных workflow успешны. Подтверждена совместимость №1353 (25 компонентов). Android244 выпущен из `b4f5da2ce0ce0563c603c958c52e69cd34bedd7d`: [CI 52195687578](https://github.com/rkfsociety/EvoHime/actions/runs/52195687578) успешен; 104 native host теста и Gradle, подписанный APK и точный хеш подтверждены. Повторный [Android CI 52197211045](https://github.com/rkfsociety/EvoHime/actions/runs/52197211045) сохранил аттестованный APK без изменения исходного SHA. Фактические загружаемые Core EXE и Android APK совпали с хешами релизов. Проверка на устройстве не проводилась.

В исходном кандидате Core987 существующий урок с непроверенной provenance возвращается без изменения confirmations, created-at, expiry и confidence; первое сохранение остаётся исходным наблюдением сбоя инструмента, не подтверждением восстановления. Обычный чат больше не получает непроверенный обзор Улья по одному пути: legacy API возвращает отсутствие данных без чтения БД, а собственный проверенный механизм Survey Улья не изменяется. Добавлены детерминированные тесты на replay до/после открытия SQLite, другой неподтверждённый task, истечение TTL и отказ от старого обзора. Core987 опубликован; производственный CI подтверждён (52200372860). Независимый проверенный источник, durable fence после forget/eviction, trusted scope identity и проверяемый целевой recall остаются открытыми задачами плана 215.1–215.2.

### Core987: выпуск и исторический узкий кандидат (28.12.2026)

Core987 опубликован из `6e5b422fa126b96873fb45f1216a4c1dab48d6b7`: [CI 52200372860](https://github.com/rkfsociety/EvoHime/actions/runs/52200372860), 1468/1468 модульных, 110/110 интеграционных и 1311 успешных вспомогательных тестов (1 пропущен); все 9 связанных workflow успешны. Подтверждена совместимость №1354, фактически скачанный Core EXE — 74 368 000 байт, SHA-256 `43bf62ae05b524c9f3bb1fcdf6c0fa234a8747971c4335654955e359bb77f303`. [Android CI 52200311515](https://github.com/rkfsociety/EvoHime/actions/runs/52200311515) сохранил аттестованный APK Android244 без изменения байтов. Живой запуск на устройстве не проверялся.

Исторический исходный кандидат Core988/Hive188 от 28.12.2026 закрывал два узких риска. Core связывает подписанную терминальную квитанцию с точным сохранённым намерением и фактическими аргументами вызова; одноимённый пропущенный вызов больше не выбирается по эвристике. При отсутствии доказуемой связи она не создаётся; повтор той же пары идемпотентен, конфликт не переписывает прежнюю связь. Hive передаёт модели карту проекта только после единой проверки актуальной привязки проекта, корня и базы: неизменная проверенная Git-карта допустима, совпадающая карта обычной папки помечена справочной, устаревшие/несовпадающие/legacy Git-карты не передаются. Старые карты сохранены в БД, новых вызовов модели и миграций не добавлено. Фактическое раскрытие ошибочной карты не зафиксировано. На дату той записи CI нового кандидата не выполнялся; в текущем коде есть проверка карты и привязки квитанции. Точная атрибуция квитанции ещё не доказывает независимость результата; подтверждённое подкрепление, защита от replay после forget/eviction, полная trusted identity и целевой recall остаются открыты.

### 31.12.2026 — специалисты Улья и Antigravity

В комплекте [1400](https://github.com/rkfsociety/EvoHime/releases/tag/compatibility-v0.0.1400) из `776d54908fb810faf82ba603b8cf05f7375a898b` опубликованы Core1045, Shell277, UI606 и CLI136; [Core CI](https://github.com/rkfsociety/EvoHime/actions/runs/52877032358) и восемь связанных обязательных workflow успешны. Проверены метаданные публикации, но не скачанные бинарники и не установленное приложение. Подписанное управление специалистами, выбор, закрепление ревизий и ручная настройка имеют подтверждённый CI; [план 220](plans/220-0-hive-project-specialists.md) открыт до фактической приёмки Королевы, назначения и маршрута в тестовом проекте. Шаблоны не реализовывались.

Подготовлены исходники ограниченного нативного пилота Antigravity CLI для обычного чата с отдельным подтверждением полномочий владельца и известным соответствием Carbon/Medium. Каталог моделей не означает доступность исполнения. Пилотная возможность остаётся выключенной до установленной проверки, а независимая изоляция для автономного Улья не подтверждена. См. [границы реализации](plans/antigravity-native-executor-boundary.md). Не было фактического модельного запроса Antigravity в установленной Еве.
