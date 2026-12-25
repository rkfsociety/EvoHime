# Hive: длительный тест Windows / Windows long-run audit — 2026-12-24

## Наблюдения / Observations

- Улей продолжил работу после закрытия окна (не выхода из приложения). Версия всего периода наблюдения не подтверждена; версия после обновления не распространяется на исторические события.
- Hive continued after window closure (not app exit). The runtime version for the entire observation period is unverified; the version after the update does not identify historical events.
- Из 138 событий состояния: 46 in-flight, 32 provider_rate_limited, 12 provider_window_exhausted, 6 recovery-dispatched. В десяти задачах до обновления: 2 завершённых обследования, 6 остановок по бюджету, 2 ошибки. Пять опубликованных коммитов подтверждены независимо; CI для этих SHA не подтверждён.
- Of 138 state events: 46 in-flight, 32 provider_rate_limited, 12 provider_window_exhausted, 6 recovery-dispatched. Ten pre-update tasks included two completed surveys, six budget stops and two failures. Five published commits were independently confirmed; CI for those revisions was not confirmed.
- Rout.my / Qwen 4 35B: 452 успешных ответа, четыре сбоя, один активный запрос на момент наблюдения; 7 589 031 токен API, 2 975 209 cache-read. Эти агрегаты включают наблюдение после перезапуска, не являются стоимостью или остатком квоты. 301 из 458 допусков запроса были отложены, медиана ожидания 1,744 с, максимум 73,922 с.
- Rout.my / Qwen 4 35B: 452 successful responses, four failures, one active request at observation time; 7,589,031 API tokens, 2,975,209 cache-read tokens. These aggregates include the observation after restart and are neither charges nor quota remaining. 301 of 458 request admissions were delayed, median wait 1.744 s, maximum 73.922 s.
- Настроенный предел — 9 RPM. Отдельный признак паузы провайдера не доказательство исчерпания токенов: в терминальных событиях нет подтверждённого HTTP 429; зарегистрированные ошибки транспорта/конфигурации не дают основания утверждать о новом лимите.
- Configured limit: 9 RPM. A provider pause is not proof of token exhaustion: no confirmed HTTP 429 appeared in terminal events; observed transport/configuration failures do not establish a new quota.

## Причины в исходниках / Source findings

- Положительные подтверждения дочерних агентов не всегда учитывались как прогресс родительского цикла; публикация могла вызвать принудительный финальный ответ до недостающей проверки. Это объясняет возможность ложного idle/duplicate статуса, но не подтверждает, что все исторические задачи выполнили требования.
- Typed child evidence did not always count as parent-loop progress; publication could force a final answer before missing verification. This explains possible false idle/duplicate outcomes, but does not prove that historical tasks met all requirements.
- Смешаны пользовательские окна бюджета, квоты аккаунта и сигнал провайдера. Они должны отображаться раздельно, без ослабления ограничений и без выдуманного времени восстановления.
- User budget windows, account quota and provider signals were conflated. They should be distinguished without weakening limits or inventing reset times.

Повтор после публикации требуется: подтвердить непрерывную работу, реальную проверку конкретного коммита, корректное ожидание и восстановление, отсутствие повторных публикаций. Логи и приватные данные проекта не публикуются.

A post-release replay is required to verify continuous operation, actual validation of a specific commit, correct waiting and resumption, and no duplicate publication. Raw logs and private project data are not published.

## Первый повтор / First replay — Core 920, Hive 166, UI 498

- 22:05–22:08 UTC+02: фактические бинарники Core/Hive совпали с опубликованными контрольными суммами, UI 498 активен. В журнале подтверждён `configured_rpm_window` при RPM=9: только минутное окно заполнено, сигнала провайдера и исчерпания токенов/квоты аккаунта нет.
- 22:05–22:08 UTC+02: running Core/Hive binaries match published checksums, UI 498 is active. The log confirms `configured_rpm_window` with RPM=9: only the minute window is full, without a provider signal or exhausted token/account quota.
- После ручного повторного запуска два исследователя работают параллельно; на промежуточной отметке 9 успешных ответов, два запроса ещё не завершены. 210 862 токена API, из них cache-read 78 336. Это короткий промежуточный снимок, не итог задачи или оценка стоимости. Проверка полного цикла публикации ещё выполняется.
- After manual restart two researchers run in parallel; the interim observation shows nine successful responses and two unfinished requests. API usage is 210,862 tokens, including 78,336 cache-read. This is an interim observation, not a terminal task result or cost estimate. Full publication-cycle verification is pending.

- В 22:09:08 наблюдение переключилось на `provider_rate_limited`: RPM уже не исчерпан, активен отдельный сигнал модели; account/token=false. Снимок интерфейса подтвердил одновременное отображение работающих агентов, причины ожидания провайдера и 0/9 RPM. HTTP-код сигнала неизвестен. Исходная карта при ширине окна 1282 px имела масштаб 45%; широкая карта и компактная полоса агентов подготовлены отдельно.
- At 22:09:08 observation switched to `provider_rate_limited`: RPM was no longer exhausted and a separate model signal was present; account/token=false. The UI showed active agents, the provider wait reason, and 0/9 RPM simultaneously. The exact HTTP code is unknown. The previous map displayed 45% zoom in a 1282 px window; a wider map and compact team ribbon were prepared separately.

## Визуальный стенд / Hive Studio — 22:37–22:40 UTC+02

- Отдельный стенд на исходниках (синтетические события, не запущенная автономная задача): золотое ядро, неподвижные узлы агентов, цветные сотовые районы, реальные для сценария зависимости и отдельные движущиеся импульсы. Проверены сценарии 5/16 агентов и 240 модулей, окна 2011×1261, 1282×1392 и 900×720. В узком окне исправлено схлопывание полосы агентов; карта и управление масштабом разделены. При плотной карте некоторые подписи доступны через выбор узла, горизонтальная полоса оставляет весь список агентов доступным. Траектории могут выходить за область обзора; доступен зум.
- Isolated source studio (synthetic events, not a live autonomous task): gold core, stationary agent homes, colored honeycomb districts, scenario-backed dependencies and distinct moving pulses. Reviewed 5/16-agent and 240-module presets at 2011×1261, 1282×1392 and 900×720. Fixed collapsed agent ribbon in compact window; map and camera controls are separate. At high density some labels require selecting a node; the full agent list remains accessible in the horizontal ribbon. Routes may leave the overview viewport; zoom is available.
- Визуальная проверка не является сборкой, автоматическим тестом, проверкой FPS или живого runtime. CI и последующая проверка установленного модуля ожидаются.
- Visual review is not a production build, automated test, FPS benchmark or live runtime verification. CI and installed-module acceptance remain pending.

## Второй визуальный проход / Second visual pass — 22:45–22:59 UTC+02

- После обратной связи добавлены объёмные многослойные платформы, голографическое ядро, светящиеся реальные связи; статические зависимости перенесены в отдельные кольцевые трассы. Файловые импульсы предпочитают короткий путь, сглаживание применяется только после проверки препятствий. Проверены на стенде 5 и 16 агентов; в плотном сценарии отдельные длинные маршруты всё ещё выходят из области обзора. Это визуальная проверка, не производительность или тест живой модели.
- Following feedback, added layered platforms, holographic core and luminous real connections; static dependencies use separate concentric cable trays. File pulses prefer shorter routes, with corner rounding only when clearance is preserved. Source studio reviewed with 5 and 16 agents; some long routes still leave the viewport in the dense preset. Visual review, not a performance or live model test.
- UI 500: Vitest shard 2 passed 488 tests (8 skipped), protocol check passed; typecheck failed with TS2339 (selection union member has no id; CI run 51663921406). Other shard cancelled, no artifact published. Guard the selection kind before reading id; UI 501 CI pending.
- UI 500: второй шард 488 тестов (8 пропусков), проверка протокола прошла; ошибка TS2339 в типизации выбора узла (CI 51663921406), первый шард отменён, модуль не опубликован. Проверка типа выбранного узла добавлена; CI UI 501 ожидается.
- Предложение вращения внешней орбиты: оценивать суммарный путь всех текущих поручений, учитывать препятствия и не двигать цели во время активных пульсов. Это следующий отдельный эксперимент, не выпущенная функция.
- Proposed orbit rotation: minimize aggregate route length across current assignments, subject to clearance, and hold targets stationary during active pulses. Separate future experiment, not a shipped feature.

### UI 501 и эксперимент поворота

UI 501 опубликован из `413510d30ff24bdd263743f0fec30d844298a086`; семь проверок GitHub Actions завершены успешно. UI: 1237 тестов прошли, 10 пропущены существующей конфигурацией. SHA-256 опубликованного ZIP: `5a51f75194aa6aacf8500cb5e96c60a0d71af3d801008a050fda35e48c603896`. На стенде в одиночном синтетическом сценарии прототип повернул кольцо на 150°, длина рассчитанного маршрута 446.887 → 215.662 (−51.7%). Это наблюдение визуального прототипа, не измерение ускорения модели. Финальное правило не допускает увеличения отдельных категорий пересечений; повтор и CI ожидаются. Android 205 добавляет нативную карту для реального снимка Honeycomb; эмулятор на домашнем ПК не найден, визуальная проверка APK пока не проведена.

### Живой Android 205 на эмуляторе и UI 502

Коммит `66156c5de65924c74d9693749c940feb533abab4`: девять запусков CI успешны. APK 205 и его latest.json сверены по SHA-256; APK 46 356 159 байт, `5d2ad3bb9e51a9f47d35938a61d93b7b224f80fc0487a7a99661b56271764309`. Android 15 (Pixel 7, Google APIs x86_64 с arm64-v8a) загрузился, APK установился, Core доступен, экран Улья открылся. В чистом личном проекте наблюдалась только Королева, без агентов и модулей. Обнаружены английские подписи карты внутри русской страницы и несоразмерно большой пустой холст. Активные импульсы, плотные раскладки и касания на заполненной карте ещё не проверены. UI 502 ZIP и манифест проверены, compatibility 1220 совпадает со стабильным файлом.

Android 206 готовит компактное пустое состояние, язык по фактической странице и орбитальный визуальный слой с реальными идентификаторами. Координаты модели, данные и существующие ограничения доступа не меняются; новый визуальный проектор не синтезирует узлы или события. Повторный запуск APK после CI необходим.

### Стенд Windows: 16 активных агентов

На UI 502 с финальным правилом столкновений в сценарии 16 агентов наблюдались длинные обходные трассы и близость нижнего модуля к краю карты. Прототип UI 503 удерживает полный эллипс модулей в обзоре и ограничивает масштаб по реальным маршрутам. На стенде в кадре с 16 агентами масштаб 69%, длинные видимые маршруты и модули помещались в обзор. Это визуальное наблюдение синтетического сценария, не доказательство отсутствия пересечений или результата выполнения живых задач. CI и повтор на большом проекте ожидаются.

### Ночной проход 25.12.2026 / Night pass

UI 503 опубликован из `b039007a277b554a6a49db060cf7da41ed4b542a`: все семь запусков CI успешны, ZIP SHA-256 `1aff3b8acdbd7e2fb5a81e8ddf4457f639939c7b18562f020ce908fc07998355`; манифест совместимости 1223 сверён со стабильным файлом.

Прототип UI 504 на изолированном стенде с 16 синтетическими агентами: короткие светящиеся следы, общая эллиптическая магистраль, полный маршрут по выбору агента. Проверены общий кадр и фокус на Индексаторе. При переходе к 240 модулям камера автоматически отдалилась до 37%, раньше 49% обрезали нижний модуль. Пересечения всех потенциальных маршрутов, FPS и живые задачи не проверены. CI ожидается.

UI 504 isolated studio: 16 synthetic agents, shared elliptical transit lane, short trails, full selected route. Overview and focus were visually checked. With 240 modules the automatic camera zoom was 37% rather than the previous clipped 49%. No claim of zero crossings, FPS performance or live autonomous task acceptance. CI pending.

UI 504 CI (51677166357): первый Vitest shard упал из-за отсутствующего импорта `ellipticRelayPaths` в новом тесте, второй отменён; APK/ZIP этой версии не опубликован. UI 505 исправляет импорт и добавляет радиальное размещение подписей с постоянным резервом места, не зависящим от статуса агента. Проверены 16 агентов и 240 модулей на стенде при разрешении 2011×1261; визуально освобождён центр, подписи расположены ближе к внешним участкам и не обрезаны в наблюдавшихся кадрах. Регрессии и CI ожидаются.

UI 504's Vitest shard failed because the new test lacked the `ellipticRelayPaths` import; the other shard was cancelled and no UI ZIP was published. UI 505 fixes the test import and adds radial labels with clearance independent of agent activity. The 16-agent and 240-module presets were visually reviewed at 2011×1261. Further CI and installed UI acceptance pending.

### Адаптация компактного окна — UI 506

UI 505 (`be2929dc4589465f5e3184df45ca1dba17b87c7b`) опубликован после семи успешных CI, ZIP SHA-256 `38d52ad4ff4f6c56761c52f8d847fa6c0d7e6378d5221be8accc6525a75e696d`. Проверен совместимый манифест с указанным исходным коммитом.

Стенд 900×720: уменьшена высота карточек (48 px при пяти агентах, на широком экране 71 px с деталями), холст вырос примерно до 372 px вместо 290 px. 240 модулей: масштаб 14% вместо 10%; при 16 агентах используются короткие метки на малом масштабе, при выборе показываются полное имя, маршрут и файл. Широкое окно 2011×1261 проверено отдельно: полные карточки и подписи сохранены. Именованный контейнер устранил ошибку применения компактных правил из-за вложенных контейнеров карточек. Синтетический стенд, не установленный runtime. CI 506 ожидается.

UI 506 isolated studio: 900×720 compact ribbon and short agent labels with full selected details. Large 240-module preset zoom 14% vs 10%; wider 2011×1261 retains full cards. Named workspace container prevents nested card queries from applying narrow styles incorrectly. CI pending.

### Повторное использование геометрии маршрутов — UI 507

При каждом сравнении кандидатов повторно вычислялись центры всех модулей, в том числе тригонометрия и шаги сот. UI 507 кеширует координаты по неизменяемой раскладке и исключает препятствия, заведомо лежащие вне расширенных границ отрезка. Точное расстояние сохраняется для потенциальных столкновений. На стенде снова наблюдались 16 синтетических агентов и переход к 240 модулям при масштабе 37%; FPS, время вычислений и установленный runtime не измерялись. Тесты равенства формулы и смены раскладки добавлены, CI ожидается.

UI 507 caches immutable obstacle geometry and skips only circles safely outside the segment bounding box; accurate penetration scoring is unchanged. The 16-agent and 240-module presets rendered on the isolated studio. No measured FPS or routing-latency claim; CI pending.

### Утренний проход 25.12 — UI 508

UI 507 из `282769b646ec8d95f68cbd74923284ca7bc57b9f`: семь CI успешны; фактический ZIP 838 440 байт, SHA-256 `ee9ff1198d5c114dc4f99cb0bac6e1443481b68212df0b95a293c1dbab1da9ce`, манифест и совместимый выпуск сверены в облаке.

UI 508: ограниченный повторный проход строит альтернативы для наиболее конфликтных маршрутов, если геометрия и длина остаются допустимыми, а пересечения строго уменьшаются. Новый регрессионный сценарий с 16 файловыми поручениями сравнивает исходную и улучшенную трассировку, проверяет сохранение всех идентификаторов и отсутствие роста пересечений. Локальный стенд не запускался после выключения домашнего ПК; CI ожидается, фактическое изменение числа пересечений ещё не измерено.

UI 507 artifacts verified in the cloud. UI 508 adds bounded refinement against other paths, accepting only strictly fewer crossings with no worse clearance and bounded length. The 16-dispatch CI regression compares baseline and refined routing; live visual acceptance and CI remain pending.

### Групповая трассировка и переходы — UI 509

UI 508 (`1dc38d04a579a5f8679d8c4ce9ba7b5256bbae76`): семь CI успешны, 1250 тестов прошли, 10 существующих пропусков. Строгие пересечения в синтетическом сценарии из 16 поручений: 24 → 23. ZIP 839 078 байт, SHA-256 `6cec0eac016beac715552f6b83f78a9bc23ce064bbd0eb9e3560e09ace5a815a`; манифест и совместимый выпуск проверены.

UI 509 пробует перестроить до шести взаимно мешающих маршрутов как единый набор, только при снижении общего числа пересечений, без ухудшения препятствий для отдельного пути и с ограничением длины. Новое поручение не наследует маршрут другого поручения того же агента. При обновлении неизменной геометрии интерполяция не выполняется; длины отрезков рассчитываются один раз на маршрут, а не для каждой точки анимации. Добавлены регрессии на идентичность dispatch и сравнение трёх этапов трассировки. CI ожидается; FPS, живой Улей и визуальный стенд не измерены.

UI 509 adds a bounded, atomic regrouping pass for congested routes, exact dispatch identity during route transitions, and one-time arc length preparation per animation frame. The previous 508 regression measured 24 → 23 strict intersections; current improvement and performance remain unmeasured pending CI and visual acceptance.

UI 509 опубликован из `52940760c9a6675e5985174a5a3c5ecfe279e9cc`: семь CI успешны; 1252 теста прошли, 10 существующих пропусков. Строгие пересечения 24 → 23 → 23: дополнительная групповая перестройка не улучшила этот сценарий, подтверждены регрессии независимой интерполяции поручений. ZIP 839 832 байта, SHA-256 `594992b8395e8b4fd188df85fc09b888e2a719d6ea8eaf463f8ad8fccddcffb9`; compatibility 1229 и alias сверены. FPS и визуальный стенд после выключения ПК не проверены.

### UI 510 — единственный маршрут каждого поручения

В UI 509 отрисовка статичной линии использовала byAgent, а поверх неё могла рисоваться линия действительного journey; при завершении one-shot линия снова появлялась до исчезновения исходного события. UI 510 рисует статичный маршрут только для фактического файлового dispatch без собственной анимации и без отметки завершения. Дубликаты идентификатора пропускаются, точка назначения выбирается по byDispatch. Нет вычисления предположительного fallback-маршрута в каждом кадре. Добавлена регрессия параллельных, отсутствующих, уже анимируемых и завершённых dispatch. Синтетический стенд в CI формирует кадры 16 агентов в широком и компактном окне и 240 модулей; он не запускает Core или модель. CI и фактические кадры подтверждены последующим запуском 51743040264.

UI 510, run [51741228514](https://github.com/rkfsociety/EvoHime/actions/runs/51741228514): 1254 теста прошли (758+496), 10 существующих пропусков, protocol/typecheck успешны. Автоматический визуальный стенд в скрытом Electron завершился таймаутом 90 с без кадра. UI ZIP не опубликован. В CI-only исправлении используется поддерживаемый headless Chromium (Playwright 1.55, тот же вариант, что в проверках сайта), запись размеров PNG и диагностика этапа захвата; production-код, версия UI и правила доступа не изменены. [Повтор CI 51743040264](https://github.com/rkfsociety/EvoHime/actions/runs/51743040264) завершился успешно: оба набора Vitest, protocol/typecheck, три синтетических кадра Улья и две темы updater, публикация UI ZIP. Фактический артефакт и SHA-256 подтверждены в [release evidence](release-evidence.md); live Core и пользовательские данные не участвовали.
