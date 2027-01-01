# Локальный ассистент: обновление приложения через доверенный Shell

## Текущая граница

Внешний клиент не управляет произвольными процессами или системными командами.
Доступ к наблюдению за версиями и запуску штатной проверки обновлений требует
явного нового согласия владельца в режиме полного доступа. Старый полный
grant без новой внутренней категории не расширяется автоматически.

- `update_request` с UUID v4 и действием `status` либо `check` подписывается
  существующим одноразовым challenge с отдельным именем операции и SHA-256
  действия. `update_receipt` имеет отдельную подпись и возвращает состояние
  ровно того же UUID. Нельзя передать путь, URL, команду, версию или режим
  установки.
- Core сохраняет ожидающую операцию в settings.db. Одновременно допускается
  одна ожидающая/выполняющаяся операция на grant. Только подтверждённый
  локальный Shell может атомарно получить поручение, после повторной проверки
  срока, версии и отпечатка grant. Он сообщает bounded receipt; повтор UUID
  не запускает действие заново. Потерянное подтверждение после получения
  поручения означает unknown, а не повод автоматически повторять эффект.
- Shell использует `ModuleUpdateService.status` и существующий
  `ModuleUpdateService.check()` через узкое main-process API. Обычная
  фоновая загрузка при включённой штатной политике сохраняется; занятый
  updater возвращает busy, неизвестный результат не объявляется свежей
  успешной проверкой. Содержимое журналов, путей, release notes, ошибки,
  URL и токены не выдаются. Ответы частного owner-протокола не попадают в
  renderer и не сбрасывают таймер обычной активности приложения.
- Версии установленных модулей заново читаются из `evohime.components.json`
  в момент подписанного наблюдения. При штатном handoff новый Shell может
  стартовать до фиксации manifest; его начальный кеш и старое
  `updater.json.available[].installed` не переопределяют свежий установленный
  набор. Уже установленные версии исключаются из устаревшего списка
  доступных обновлений. Нечитаемый, пустой, повреждённый или неоднозначный
  manifest означает failed с пустым установленным набором, а не выдачу
  старых версий. Это наблюдение manifest, а не криптографическое
  подтверждение уже работающего бинарника. Состояние completed означает,
  что получен ответ на проверку/наблюдение, не что обновление установлено.
  Самостоятельное применение или принудительный рестарт этим API недоступны.

Новый кандидат Shell использует отправку только по действующему соединению:
потерянный запрос не становится отложенным действием после переподключения.
Недоступная квитанция отмечается ограниченным диагностическим кодом этапа
и причины, без ID, URL, логов нативного worker, ключей и исключений. Частые
ошибки ожидания/получения запроса ограничиваются по частоте. Этот кандидат
не добавляет apply; подтверждение CI/живой проверки требуется отдельно.

## Следующий этап: точное применение

Нативный updater сейчас сам выбирает актуальный набор модулей. Простая
передача внешнего `restart()` не закрепляет конкретный комплект и потому
недостаточна. Требуется в рамках существующей транзакции updater:

1. Штатный check/stage формирует канонический release plan ID из repository,
   compatibility release SHA и полного упорядоченного списка module id,
   version, artifact SHA-256 и size. Core/Shell получает только ID и безопасную
   версионную сводку. Не подменять release plan меткой `latest` или текущим UI.
2. Отдельная явно согласованная типизированная операция apply принимает
   только UUID и plan ID, никогда URL/путь или произвольные аргументы.
   Core сохраняет durable receipt и повторно проверяет действующий grant
   перед выдачей разрешения Shell.
3. Shell применяет существующую проверку `isShellBusy` и
   `isIdleForAutoApply` непосредственно перед хенд-оффом. Неизвестная
   активность, работающие задачи, ремонт, микрофон/недавняя активность
   и неподходящее состояние updater означают defer. Не закрывать задание
   пользователя ради обновления и не форсировать процессы. Нужна общая
   краткая reservation для входящих задач на время штатного хенд-оффа,
   не препятствующая отзыву доступа.
4. Production updater под своим эксклюзивным lock перепроверяет тот же
   plan ID, trusted HTTPS release manifest и размеры/SHA-256 staging-файлов,
   после чего использует существующий updater transaction, backup,
   relaunch и health-check. Обновившийся набор релиза — конфликт, новый
   запрос, не автоматическая подмена цели. Нельзя считать хэши проверкой
   Authenticode-подписи, которой текущий проверенный код не устанавливает.
5. Completion после рестарта сверяется с exact installed plan и новой
   живой Core generation/health; receipt различает applied, failed,
   rolled_back, pending и unknown. Не переисполнять неизвестный apply.
   Инсталлятор/запуск от имени администратора подчиняются обычным
   правилам платформы и UAC.

## Привязка при перезапуске

При сохранении независимого stdio MCP-процесса обычный рестарт Eva не
требует нового ключа: grant в Core SQLite сохраняется, следующий
подписанный вызов получает свежий challenge. Срок разрешения остаётся
24 часа. Перезапуск самого MCP процесса пока создаёт новый ключ.

Для явной опции «запомнить этот адаптер» безопасный следующий этап —
отдельный установленный локальный signer с Windows DPAPI текущего
пользователя (не machine-wide), user-only ACL, отказом от reparse
points, атомарным encrypted credential storage и downgrade-safe
форматом. Он хранит private key без plaintext на диске и выполняет
подпись challenge внутри signer: ни Node/MCP API, ни argv/stdout/log,
ни удалённый сервис не получают private key. Initial owner consent,
отзыв, срок и версия grant действуют как прежде. DPAPI не защищает
от произвольного доверенного процесса того же пользователя, поэтому
нужны проверенный signer entry point и явное согласие, а не auto-approve.

Проверки CI: физический Windows packaged smoke с отказом старому grant,
подтверждением нового полного grant, повторным UUID, чужим Shell,
отзывом до claim, потерей ack, повторным запуском приложения; для
будущего apply — смена release между check и apply, busy active task,
плохой digest, native lock conflict, rollback и health после restart.
Не считать синтетические тесты доказательством установленного релиза.

## Нативный prerequisite: точный план и staging (следующий кандидат)

Нативный worker поддерживает отдельный строгий режим формирования плана
`--check --pin-compatible-plan --plan-request-id <uuid-v4>` и подготовки
`--stage --expected-compatible-plan <plan_id> --plan-request-id <uuid-v4>`.
Разрешён только точный набор аргументов с необязательным абсолютным
`--install-dir`; неразрешённые, повторные или нераспознанные параметры
отклоняются. UUID — новый уникальный идентификатор каждого запуска worker. Это внутренний контракт обновлятора,
а не внешний MCP-вызов, разрешение на установку или совет запускать
исполняемый файл вручную. Обычный режим не меняется.

Строгий check получает только свежий официальный GitHub compatibility
release asset, сравнивает его точный размер и SHA-256 с метаданными API
(при отсутствии digest, ID или сети отказывает, не использует локальный
fallback). Plan ID связывает ID релиза и asset, digest точных байтов
манифеста, начальный установленный набор, порядок выбранных компонентов
и SHA-256/размер конкретных артефактов. Записанная версия updater должна
точно совпадать с версией исполняемого worker: строгий режим не исправляет
или нормализует исходный снимок. При смене манифеста, версии или выбранного
набора старый plan ID не разрешает даже staging. В этом этапе
listener-runtime, самообновление updater и неизвестные компоненты не
поддерживаются: для них нужна отдельная проверка/цепочка handoff.

Strict stage повторно выполняет свежую проверку под native updater lock,
сопоставляет ожидаемый plan ID до изменения staging, затем использует
существующий проверенный загрузчик. Даже при совпавшем ZIP cache повторно
распаковывает выбранные архивы из проверенных и скопированных байтов;
прежнее наличие sentinel файла не доказывает актуальность распаковки.
Отдельный результат `update-state/pinned-plan-receipt.json` содержит UUID
конкретного запроса, действие, фазу и план. Требуются одновременно нулевой
код завершения worker и совпадение UUID/действия/фазы receipt. Запись
обязательна даже для `up-to-date`: ошибка записи, синхронизации, замены
или чтения результата означает ненулевой выход, а старому receipt нельзя
приписывать успех нового запуска. Повторять тот же UUID нельзя. Поле
`pinned_plan.stage_verified` получает true только после успешной
подготовки. Это не доказательство установки или подписи Authenticode.
Обычный `updater.json` строгим режимом не меняется.

Вызов `--apply --expected-compatible-plan` пока отклоняется до побочных
эффектов. Причина: обычный apply может останавливать сервисы до сигнала
закрытия Shell. Для внешнего ассистента нужен явный Core reservation,
который блокирует новые задачи до завершения handoff, не отменяя уже
активные задачи и не обходя обычные разрешения. Также необходима durable
receipt после перезапуска и сверка фактического здоровья/версий.

### Admission prerequisite (internal, no production route)

Windows shared IPC library `update_admission` contains an independent OS
shared/exclusive lock primitive for a dedicated owner-protected data directory.
A permit must precede durable effect admission and survive until all effects
and children settle; an exclusive reservation refuses existing shared holders.
The state record is generation/operation/plan-bound and durably closed before
returning the reservation. Dropping it leaves the record closed; only the
matching live pre-handoff guard can abort. Missing or corrupt state refuses
admission, never automatically initializes an existing directory. Existing
ACL/reparse/single-link checks protect the dedicated state. The caller must
establish the canonical trusted installation data root; it is not supplied by
the remote assistant. New cross-process tests use independent test processes
rather than assuming an in-memory lock proves the OS behavior.

There is **no production integration, native handoff, automatic recovery or
remote apply** yet. Before enablement, every Core/IPC/standalone Hive/provider
effect path, queued work, scheduler and startup recovery must participate;
the app's older/nonparticipating runtime must fail capability negotiation.
Native apply cannot begin before verified graceful exit and a transaction that
includes the exact installed manifest and mandatory generation-bound health
receipt. The ordinary updater and startup Hive autonomy settings are unchanged.

## Диагностика фоновой установки

Фаза native staged означает, что компоненты подготовлены, но ещё не установлены.
Shell пишет updater.background_phase только при смене фазы, а
updater.auto_apply_decision — только при изменении причины ожидания или
подтверждении готовности. Это фиксированные коды проверки Core, renderer,
фокуса Евы, ремонта, свежего состояния Улья, периода тишины и worker/backoff;
содержимое чатов, черновиков, идентификаторы задач и пути в них не передаются.
Логи помогают различить подготовку от фактического применения, не запускают
проверку или установку и не меняют существующие условия безопасного перезапуска.
