# Android Hive: фоновая автономность — source audit 2026-12-22

Проверен checkout b792aa035531815241a77d6fe5b844a7b9a5ec7a.
Локальные сборки/тесты не запускались по правилам проекта. Реальное устройство
и непрерывный 8/24-часовой прогон недоступны; не считать автономность принятой.

## Что уже есть

- Один Core durable scheduler и журнал, immutable определение проекта, модели,
  провайдера и разрешения публикации; claim/generation, coalesce и skip-if-running.
- JobScheduler с сетью, persisted periodic wake не чаще 15 минут; одна активная
  occurrence, native absolute timeout 480 секунд и явная отмена.
- После смерти процесса незавершённый запуск блокируется; следующий разрешённый
  интервал создаёт новую occurrence. Это не восстановление точного модельного
  контекста середины шага. Пропущенные интервалы не воспроизводятся пачкой.
- Foreground dataSync service принадлежит пользовательским сетевым операциям;
  не используется как обход системного ограничения для расписаний.

## Исправления по исходникам

- JobService инициализирует native TLS без Activity, сообщает сбой, после
  успешного dispatch может запросить следующую OS wake для уже готовой очереди.
  Действующие jobs восстанавливаются по durable расписанию при открытии приложения.
- Пауза отменяет queued/running в БД и направляет native stop по ID даже если UI
  закрылся. Race queued при выключенном расписании очищается перед выдачей due.
  Удаление выключенного расписания оставляет историю.
- При намерении публикации без подтверждённого receipt Core отключает дальнейшие
  циклы и отменяет ожидающие. Возобновление после неопределённой публикации
  требует явного подтверждения проверки GitHub. Никакого автоматического replay.
- Убран декоративный город из основной вкладки Улья. Карточка показывает
  выбранный проект, последний durable state, elapsed time, ожидаемую отметку
  расписания (не гарантированное время), живую фазу при наличии процесса,
  фактические известные наблюдения лимитов модели и явные кнопки.
  Нет выдуманных процентов и гарантированных таймеров. Создание цикла по карте
  проекта заполняет редактируемое поручение; доступ GitHub и публикация по-прежнему
  требуют отдельного разрешения.
- Сохранены JobScheduler, сетевое ограничение, лимит 480 секунд и существующий
  model gateway. Нет нового сервиса, постоянного wake lock или скрытого retry.
  Provider wait может закончиться ограниченным timeout; следующая occurrence не
  равнозначна точному resume. Этот критерий остаётся открытым, как и непрерывный
  roadmap cursor, проверка CI между автоматическими публикациями и реальные
  длительные прогоны.

Android 15 при target SDK 35 ограничивает dataSync foreground services суммарно
6 часами за 24 часа и требует stopSelf при onTimeout. BOOT_COMPLETED не может
запускать dataSync FGS. Doze и App Standby могут задерживать JobScheduler, а
force-stop прекращает выполнение до явного запуска пользователем.
Официальные источники:
- https://developer.android.com/develop/background-work/services/fgs/timeout
- https://developer.android.com/about/versions/15/behavior-changes-15

## Приёмка на Android

8 часов: открыть утверждённый тестовый проект с бесплатной моделью, создать
read-only цикл 15 мин, закрыть Activity, фиксировать durable run IDs, state,
начало/конец и provider requests; проверить один активный запуск, отсутствие
запросов после Pause (уже отправленный запрос может быть списан), Resume,
потерю/возврат сети, Doze и смерть процесса. Не отключать системные защиты,
не выставлять платную модель и не использовать реальные публикации для теста.

24 часа: повторить сутки на выбранном устройстве с screen off, Doze, reboot,
обновлением APK; записать время OS wake, пропущенные интервалы, количество
новых/повторных run IDs, состояния, расход запросов/батареи, лимиты и возврат
сети. Separate publication fixture: прервать проверяемый тестовый write
между intent и receipt, удостовериться, что цикл заблокирован и дальше не
публикует; проверить GitHub, затем вручную разрешить возобновление.
При отсутствии устройства результаты этих сценариев оставлять unknown.
Не считать задержки Doze неисправностью или успехом непрерывной службы.

## CI release evidence (2026-12-22, UTC)

[Core 874](https://github.com/rkfsociety/EvoHime/actions/runs/51191982157) and [Android 160](https://github.com/rkfsociety/EvoHime/actions/runs/51191853531) passed and published; [UI bundle 476](https://github.com/rkfsociety/EvoHime/actions/runs/51194233471) passed after the type-only follow-up on `07dbda831ed8f8987c0c24346b60d65816f9f928`. [Compatible release manifest](https://github.com/rkfsociety/EvoHime/actions/runs/51194920055) and router passed. The source regression checks are green. Live 8/24-hour Android execution, battery consumption, transport availability and real model/session telemetry remain separate acceptance criteria. No user-device or live model results inferred from CI.


### Выбор модели для расписания (Android 197, исходники)

Форма создания расписания и режима roadmap выбирает подключённый
провайдер и модель самостоятельно от настроек чата. Прежняя модель
чата лишь начальное значение для соответствующего провайдера.
Сохраняются существующие поля definition provider/model; смена
композера после создания расписания его не меняет. Ключ используется
существующим HiveJobService из Android Keystore по provider, ключи
не копируются в definition. Список моделей — общий gateway catalog,
устаревший ответ другого провайдера/ключа игнорируется. Отсутствие
модели требует явного выбора; никаких автоматических платных
подстановок. Проверки доступа, публикации, pause/stop и durable
runtime не изменены. CI и живой запуск расписания ещё ожидаются.

### Android: вылет при старте Улья — 25.12.2026

В 00:26 UTC+02 пользователь получил системный диалог о повторном сбое. На
предоставленном снимке отчёта: `java.lang.SecurityException: android.permission.ACCESS_NETWORK_STATE required for jobs with a connectivity constraint`,
`HiveJobService.schedule:28` → `MainActivity.renderHiveDashboard:3401`.
У текущей ветки Android 206 манифест не содержит ACCESS_NETWORK_STATE,
хотя оба задания требуют доступной сети. Версия со снимка отдельно не
подтверждена. Android 207 объявляет обычное разрешение проверки состояния
сети, сохраняет сетевое ограничение, делает отказ JobScheduler безопасным,
записывает результат в закрытый журнал и показывает недоступность фонового
планирования в Улье. Разрешение на публикации, ключи и доступ к сети не
расширяются. Регрессии: контракт манифеста и SecurityException, отказ и
успех планировщика. CI и живой запуск на эмуляторе ожидаются; снимки
пользователя не входят в репозиторий.

User-reported Android crash points to a missing normal network-state
permission for constrained JobScheduler jobs. Android 207 adds the
permission and guards scheduler failures; CI and live emulator acceptance
remain pending.

### Проверка опубликованного Android 207 на эмуляторе

Публикация `5908e372ff52857baabff5587163b897d5c426ad`, [Android CI 51680203198](https://github.com/rkfsociety/EvoHime/actions/runs/51680203198), все восемь связанных запусков успешны. Подписанный [APK 207](https://github.com/rkfsociety/EvoHime/releases/tag/android-v0.0.207) 46 356 395 байт, SHA-256 `14962d098ab089371804453c1ab2b7ac998bb870aaf617ad20188cb4ab9ea523`, сверены latest.json и source_commit. На изолированном Pixel 7 / Android 15 (AVD) обновление `adb install -r` выполнено, версия 0.0.207 target 35, `ACCESS_NETWORK_STATE: granted=true`. Холодный запуск MainActivity 511 мс, процесс оставался жив; в полученном журнале начиная с 00:53:45 локального времени нет строк с сигнатурами предыдущего сбоя. Полноценное задание Улья не запускалось: отдельный доступ к окну не подтверждён, данных о реальном устройстве пользователя после обновления ещё нет.

CI and the installed emulator confirm the packaged permission and startup, not the complete scheduler/job lifecycle.

### Проверка опубликованного результата фонового Улья — Core 921 / Android 208

Ревью `mobile_background.rs` и `portable_background.rs` показало отдельный дефект фонового расписания: интерактивный чат уже сверяет опубликованный SHA и содержимое, но расписание записывало receipt и принимало единственный зелёный ответ CI за завершение. Проекция истории для любого незавершённого receipt подменяла исход результата общим `publication_confirmed_ci_pending`, скрывая текст результата и ошибку CI.

Используется существующий `verify_published_plan` (точный неизменяемый SHA, родитель, состав, режимы и содержимое файлов) с ограничением времени; квитанция публикации сохраняется до чтения. При успешном чтении `observe_publication_ci` требует три одинаковых полных снимка со строго разнесённым временем; ожидание выполняется только для предварительно зелёного набора, не более трёх запросов статуса, внутри прежнего системного окна задачи. Неизвестные/текущие/неуспешные проверки не выдаются за завершённые. Новых запросов к модели, повторных публикаций, grants или системных режимов нет. При истечении времени подтверждённая квитанция сохранена. Старое поведение предотвращения неопределённой повторной публикации не ослаблено.

Существующий журнал run events сохраняет доказательство по тому же SHA и числу файлов; Core оставляет результат неполным, пока собственная проверка файлов и CI не подтверждены. История сохраняет сообщение результата и различает неопределённую публикацию, подтверждённый коммит без readback, CI pending/failed и подтверждённую публикацию без завершения цикла. Android показывает локализованные объяснения. Добавлены регрессии wrong SHA/count, отсутствие доказательства, отказ CI, успешный readback/CI и видимые сообщения. Отложенное повторное наблюдение CI после завершения системного окна остаётся отдельной задачей; CI и установленный Android ещё не проверены.

The scheduled Hive host now reuses the immutable-SHA readback and conservative CI observation already used in interactive chat. The existing durable run receipt is retained, no write is replayed, and incomplete verification cannot be projected as a completed run. Missing/failed/settling evidence stays explicit. CI and a real scheduled job are pending; deferred CI polling after the job window is not implemented here.

Core 921 / Android 208 опубликованы из `9c02af723eb43a6da6ef843b36133c2cbed54b79`; [Core CI](https://github.com/rkfsociety/EvoHime/actions/runs/51738445348) — 1291 unit-тест (155+1136), включая две новые регрессии публикации; [Android CI](https://github.com/rkfsociety/EvoHime/actions/runs/51738355939) — 80 нативных тестов и сборка/публикация. Core EXE 71 473 152 байта, SHA-256 `cb18cfa2f130acfa4b308fd1749b0ef9e5e890ca1df1f89209ba704183169fe5`; подписанный APK 46 408 667 байт, SHA-256 `6ecf16624c267248b5e920869eccbadaddbb05058917b3062dd0395293272a49`; latest.json и alias совпадают, совместимый манифест сверён с исходным SHA. Физический запуск на Android 208 и длительная автономная работа ещё не проверены.
