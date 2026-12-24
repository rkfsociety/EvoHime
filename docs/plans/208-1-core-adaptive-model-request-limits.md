# План 208.1 — Контракт, storage и совместимость лимитов моделей

## Scope и изменяемые контракты

1. Ввести явный `TrafficScope` (`chat` / `hive`) во внутренний model request
   context и провести его от Core task/session binding до provider admission и
   dispatch journal. Hive child tasks сохраняют Hive scope.
2. Ввести режим лимитов `auto` / `manual` для профиля, модели и scope. Для
   профилей без существующих явных caps default — Auto. Старые включённые
   ненулевые caps читаются как Manual; их значения не мигрируют в auto estimate.
3. Ввести typed запись выученной оценки четырёх окон: nullable cap каждого
   окна, provider/model/profile scope, источник наблюдения, число подтверждений,
   уверенность, время последнего обновления и версия алгоритма. `Unknown` не
   кодируется нулём, потому что manual zero означает unlimited.
4. Хранить оценки и историю калибровки в SQLite, принадлежащей Core. Добавить
   миграцию и bounded store API. Использовать существующие model dispatch
   markers для оконного учёта; добавить scope только если текущего контракта
   недостаточно. Не создавать дублирующий журнал запросов.
5. Provider settings сохраняют только пользовательский режим и явные ручные
   значения. Learned caps хранятся отдельно, поэтому обучение не перезаписывает
   профиль и ручной возврат к Auto не теряет накопленную оценку.
6. Добавить Core-facing trait/событие для gateway feedback и загрузки
   сохранённых оценок. `model-gateway` не получает прямую зависимость от
   `evohime-local-storage`.

## Зависимости

### Блокирующие

- План 208.0; `model_requests` dispatch lifecycle; актуальный SQLite migration
  runner и backup contract; provider profile identity; session/task binding.

### Опциональные

- Существующие model catalog capability records: не расширять их rate-limit
  семантикой, если они не являются источником provider rate limit.

## Хранение и recovery

- Ключ оценки включает traffic scope, стабильную идентичность provider
  profile/route и точный model ID. Секреты и необратимые digest от ключей не
  входят в ключ или payload.
- Хранить только bounded число последних нормализованных сигналов на ключ;
  истёкшие request markers очищать через существующий retention owner.
- Core restart загружает learned estimates заново. Pending request и его
  sleep/retry state не сериализуются и не возобновляются.
- Миграция аддитивная. Ошибка загрузки learned state не меняет и не удаляет
  manual configuration; конфигурация остаётся валидной.

## Уточнение реализации, 2026-12-23

В исходном checkout действующий `model_requests.dispatch_at` привязан к
planned provider/model из ledger; при fallback отсутствовала фактическая
идентичность выбранного маршрута, а Chat/Hive не разделялись. Сохраняются
аддитивные поля `dispatch_scope`, `dispatch_provider`, `dispatch_route`,
`dispatch_profile`, `dispatch_model` в той же строке, схема provenance 4.
Marker и binding пишутся атомарно один раз из наблюдаемого gateway
`ProviderCapabilitySnapshot`: фактический provider kind, стабильный route,
опциональный configured profile и точная model. `TrafficScope` передаётся
явно отдельным полем из владельца Core task через потомков,
multi-sample/decomposition. IPC принимает hive-system только от
аутентифицированного shell, отбрасывает пользовательские hive/hive_fallback
hints обычных чатов. In-process HiveCoordinator передаёт внутренний trusted owner wrapper через
тот же bounded command queue, сохраняя исходную optional route hint; wrapper
обрабатывает только один StartTask и не меняет маршрутизацию или права.
Системная Hive conversation подтверждается на IPC boundary, в том числе
при доверенном восстановлении; обычный StartTask без такого owner — Chat. Делегированные и read-only агенты наследуют
scope родителя, обычный/default context — Chat. Смена выбранной модели или
фактического маршрута scope не меняет. Prompt, endpoint, credentials и digest ключа не используются.
Старые и неподдержанные записи остаются unbound, а не угадываются; если
новые метаданные недоступны, прежний marker восстановления сохраняется.

Запрос четырёх rolling windows по точному scope/provider/route/profile/model
возвращает только эти marker-записи; прежняя агрегированная проекция не
меняется. Это диагностический первый route-preparation marker Core, не
точный сетевой счётчик: внутренние retries/fallback внутри одной gateway
операции не получают самостоятельной строки, memory extraction пока
оставляет scope неизвестным, смена credentials/настроек того же alias не
различается по секретному идентификатору. Поэтому эту выборку не применять
как admission cap до интеграции фактических попыток и надёжной route
identity в gateway. Physical provider/token quota и существующие manual caps
не разделяются и не ослабляются. SQLite store learned estimates существует,
но его загрузка/feedback и независимое admission остаются открытыми.
Добавлены migration/reopen, scope-isolation, immutable marker, scope ownership/IPC
spoofing и Core chat dispatch fixtures; CI/приёмка ещё не подтверждены.

### Исправление конкурентного открытия SQLite (Core 880)

CI Core 879 (run 51284969008, support libraries) выявил `SQLITE_BUSY`
в существующем тесте `concurrent_appends_stay_atomic_and_hash_stable`:
507 остальных storage-тестов прошли. Новая миграция v4 запрашивала deferred
write transaction при каждом открытии, поэтому переход от чтения схемы к
записи мог конфликтовать с параллельным соединением. Готовая схема теперь
проверяется только чтением; отсутствующие элементы добавляются атомарно
после получения writer slot через `BEGIN IMMEDIATE` и повторной проверки.
Добавлены регрессии чтения готовой схемы при занятом writer slot без retry
и одновременной миграции четырьмя соединениями. Старый marker и неизвестный
scope сохраняются. Core 880: CI 51287679738, support job 158430702625 подтвердил 510 storage-тестов без ошибок, включая прежний конкурентный тест и обе новые регрессии. Все проверки Core, Android 166, router, compatibility и Pages зелёные; версии опубликованы. Живой провайдер и device replay не проверялись.

### Атомарное обновление learned estimate (Core 881)

Ревью существующего `model_rate_limit_estimates_store` обнаружило ту же
модель deferred read-to-write, что ранее встретилась при миграции.
До подключения обратной связи gateway проверка свежести перенесена в один
атомарный `INSERT ... ON CONFLICT ... DO UPDATE ... WHERE`: параллельные
записи не перезаписывают более новое наблюдение и не выполняют upgrade
из read transaction. Неположительные оценки, нечисловая/выходящая за [0,1]
уверенность и отрицательное время не сохраняются; старые некорректные
строки игнорируются при чтении, но не удаляются. Добавлены тесты четырёх
параллельных соединений, невалидных наблюдений и совместимого чтения.
Это подготовка существующего store, не новая подсистема и не включение
автоматического admission; физические ограничения провайдера и ручные
настройки не изменены. Core 881 CI 51299094273, support job 158469271360 подтвердил 513 тестов storage без ошибок, включая все три новые регрессии. Core 881 и Android 169 опубликованы, router/Pages/manifest/CI зелёные. Gateway ещё не загружает learned estimates.

### Связь реального маршрута Core с provider-reported estimate (Core 883)

Добавлен узкий путь наблюдения в существующем gateway: адаптер LiteRouter
возвращает только точные положительные целые RPH/RP4H для совпадающего
free-model из свежего кеша официального `balance`. Общие account caps,
кредитные/токеновые окна, неизвестные, противоречивые и дробные значения
не превращаются в модельные оценки. Кеш из другого credential, stale либо
отсутствующий вообще не принимается; отдельный сетевой вызов отсутствует.
Время наблюдения — время фактического получения snapshot, а не время чтения.
Core hook выбранного маршрута использует уже имеющийся authoritative
`ScopedDispatchBinding`: provider, route, optional profile, точная модель,
Chat/Hive. Existing estimate store сохраняет provider_reported observation
с confidence 1.0; составная версия ключа `route-v1` длино-префиксная, без
сырых credential/digest/endpoint; legacy profile-only rows не угадываются.
Повтор чтения того же snapshot не меняет строку, старый snapshot не затирает
новый, storage error не блокирует запрос. Добавлены тесты кеша/изоляции
credential, model/route/profile/scope, повторной записи и реального Core
helper. Это факт наблюдения, а не автоматическое разрешение на запрос;
никаких изменений manual или физических caps и отдельного журнала.
Текущий desktop Core hook подключён; portable Android agent и применение
learned caps ещё открыты. Ротация credential того же alias не создаёт
идентичность в хранилище; нельзя использовать старое наблюдение для admission
без подтверждения свежего текущего маршрута. Core 883 CI 51311016875: 514 storage, 193 gateway и 1240 Core tests без ошибок; регрессии кеша, точного маршрута, изоляции и Core writer прошли. Core 883/Android 171 опубликованы, все блокирующие CI зелёные; физическая приёмка отсутствует.

### Подключение того же пути на Android (Core 884)

`PortableModelSession` владеет единственным explicit route, без fallback;
доверенный JNI-хост назначает Chat обычному чату, Hive — запланированному
заданию после durable claim. Дочерние специалисты наследуют scope родителя
из объекта session, а не из /team, текста модели или имени чата. Совместимый
обычный конструктор по умолчанию остаётся Chat. После каждой попытки
считываются только свежие числовые наблюдения из имеющегося official cache;
в том числе после ошибки, когда adapter уже обновил баланс обычным путём.
Запись проходит через тот же Core journal helper и store, что desktop,
с точной моделью, route/profile и scope; отсутствующее evidence не берёт
storage lock, ошибка сохранения не меняет результат provider и не вызывает
повторный запрос. Регрессия двух explicit portable sessions проверяет
раздельные записи Chat/Hive. Native JNI call sites передают scope явно.
Автоматический admission и реальные device/provider испытания всё ещё
открыты. Core 884 CI 51316334347: unit job 158528111709 подтвердил 1241 тест Core без ошибок, включая desktop/portable evidence regressions. Android 172 CI 51316200940: native job 158527624449 подтвердил 68 тестов, Gradle tests успешно завершились. Версии опубликованы, все блокирующие CI зелёные; физическая приёмка не проводилась.

### Восстановление отсутствующего хранилища оценок (Core 901)

В актуальном checkout `SCHEMA_VERSION = 189`: migration v190 создаёт
`model_rate_limit_estimates` при переходе из более ранней версии, но
пользовательская БД, уже имеющая номер 189, пропускает migration runner.
Core writer обращался к таблице напрямую. Следовательно, на обновлении
старой БД с тем же номером записи могли не сохраняться, хотя чистая
установка и тесты отдельного store проходили.

Existing startup schema installer теперь гарантирует наличие таблицы и
индекса после всех миграций, до prepared connection. Готовая схема
проверяется чтением; отсутствующие элементы создаются атомарно под
immediate transaction, строки сохранены. Аналогичная проверка
выполняется на уже проверенной staging-копии при восстановлении backup
того же schema version, до live swap; архив и предыдущий журнал не
изменяются. Номер схемы намеренно остаётся 189: дополнение аддитивное,
а текущий механизм восстановления сравнивает версии backup строго.
Это сохраняет совместимость существующих архивов и не меняет прочие
миграции. Отдельная миграция destructive data или расширение permission
не нужны. При несовместимой/повреждённой БД сохраняются действующие
проверки целостности и отказ, а не скрытие ошибки.

Три регрессии: startup уже текущей версии без таблицы, повторное
открытие и восстановление индекса с сохранением записей; read-only
проверка готовой схемы при занятом writer slot; восстановление старого
архива с сохранением журнала и неизменного исходного backup.
Core 901 / Android 188 опубликованы: [Core CI](https://github.com/rkfsociety/EvoHime/actions/runs/51483865018), [Android CI](https://github.com/rkfsociety/EvoHime/actions/runs/51483781144), [manifest 1184](https://github.com/rkfsociety/EvoHime/releases/tag/compatibility-v0.0.1184) подтверждены для одного SHA.
Живой сценарий обновления на устройстве ещё не проверен; Auto admission
по-прежнему не включён.

## Verification

- Storage round-trip для Auto estimate всех четырёх окон, scope, source,
  confidence и алгоритм-версии.
- Миграция со старой схемы и восстановление backup.
- Совместимость старых provider JSON: явный ручной cap остаётся Manual;
  пустая/новая запись становится Auto; неизвестные/неполные estimates не
  превращаются в нулевые caps.
- Scope-key tests доказывают, что одинаковый provider/model в Chat и Hive
  имеет раздельные данные, а чаты между собой делят одну запись.

## Rollback

- Отключить применение auto estimates и оставить прежние manual config values.
  Аддитивные learned rows можно оставить неиспользуемыми; ручной JSON и
  совместимый IPC не требуют destructive migration.

## Критерии выхода

- [ ] Core владеет durable learned state.
- [ ] `TrafficScope` подтверждён авторитетным контекстом и попадает в dispatch
      history без prompt/secret данных.
- [ ] Существующие ручные значения и старые профили сохраняют смысл.
