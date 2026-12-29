# План 187.0 — Универсальное управление ПК Windows (Core-owned Computer Use)

Статус: Частично: подписанное управление выбранными окнами и проверка эффекта. Проверить на Windows безопасное редактирование и чтение результата, затем cross-app сценарий. Исторический источник — issue #163.

## Исторические этапы реализации (не полная приёмка)

Добавлен read-only Windows adapter в существующий сервис: `computer_use.screen_info`
перечисляет мониторы, `computer_use.window_candidates` возвращает ограниченный
список видимых окон с PID, временем создания процесса, HWND и геометрией.
Кандидаты не являются разрешением или токеном действия: повторное создание
HWND внутри процесса ещё не отслеживается. Сборка и тесты read-only Win32
adapter подтверждены CI коммита d721652. Добавлен отдельный read-only
`computer_use.observe_window`: строгая проверка выбранного окна, ограниченный
UIA control-view sample без значений полей и без перехода в другой процесс.
Сборка и lint UIA прошли CI 6d23ce3, но tests gate остановился на rustfmt;
исправление подтверждено успешным CI 533d90c. Реализован узкий
UIA Toggle adapter для checkbox/toggle button: удерживает исходную COM
ссылку, одноразовое наблюдение на 30 секунд, перепроверяет окно, элемент,
исходное состояние, foreground/focus/cursor и отдельно читает новое состояние.
Повторная проверка ancestry, password boundary и focus выполняется также
перед dispatch и после readback; GUI acceptance ещё требуется. Добавлен
независимый known-answer HMAC-тест протокола.
Проверка signed Core approval требует HMAC с секретом текущего дочернего
процесса и привязкой к session/observation/node/before/desired/approval_id.
Сервис сохраняет в памяти тип, полную подпись и границы флажка из образца.
Пустая или усечённая подпись и некорректные границы исключают переключение.
Изменение любого из трёх признаков до вызова требует нового наблюдения,
после вызова даёт unknown_outcome. Совпадение этих признаков не гарантирует
идентичность строки виртуального списка. Требуется проверка на Windows.
Core проверяет владельца и обязательное разрешение четырёх нативных операций
при регистрации. Для observe_window сверяет ответ с выбранным окном,
проверяет ограничения выборки и отклоняет выдачу токена без сессии.
На момент этой ранней проверки действия из чата ещё не были подключены. В текущем коде существуют `window_control` и подписанные операции над выбранным окном; сквозная приёмка безопасного ввода на Windows остаётся открытой.

Windows Core регистрирует `app_inspect` в ToolRegistry с разрешением ShellExecute, как у `app_open`. По PID инструмент запрашивает кандидатов и читает UIA только при одном совпадении в неусечённом списке. В модель возвращаются только PID и счётчики выборки без подписей и токенов. Пропущенные окна и смена процесса до перечисления возможны. Связь с исходным запуском приложения не гарантируется. Проверка в живом чате Windows ещё требуется.

Core сохраняет процесс computer-use между вызовами после первого Invoke.
Проверка доступности не сбрасывает активный сеанс. При ошибке обмена
процесс закрывается без повтора вызова. Для execute_toggle требуется
уже открытый сеанс. Одноразовость и срок действия наблюдения не меняются.
Повторное использование сеанса проверено на уровне логики транспорта,
проверка с реальным окном Windows отложена.

Core ещё не формирует такую подпись после durable approval, поэтому
агентный dispatch остаётся неподключённым. Скриншоты, ввод текста,
универсальный click и Windows GUI acceptance ещё не готовы.

## Цель

### Пассивное наблюдение за работой

Core поддерживает явно запущенный сеанс выбранных окон через существующий Computer Use и цикл источников событий. Уведомления Windows и UI Automation дают ограниченные наблюдения без ввода. По отдельному выбору доступен локальный OCR при отсутствии UIA. Файловые события проекта проверяются по стабильному содержимому. Журнал различает наблюдение, подтверждение и пробелы. Управление и исключения доступны в «Запланировано». Подробности и ограничения описаны в [локальном наблюдении](../local-observation.md).

Расширить metadata-only native_computer_use_runtime до Core-owned Windows execution с exact window identity, fresh observation, UI Automation-first action, background-first delivery и отдельной postcondition verification.

### Продуктовый контракт (уточнён 2026-12-18)

- Ева — универсальный локальный оператор Windows: по цели пользователя выбирает приложения, изучает доступные интерфейсы, выполняет многошаговые действия, проверяет эффект и передаёт результат между приложениями. Не ограничивать область применения workspace, заранее известными программами или UI Automation. CAD, офис, браузер, системные настройки, файлы, терминал и допустимые сценарии в играх — примеры, не whitelist.
- Обычный чат является самостоятельной точкой входа; Улей, workflow и голос могут делегировать через те же Core-owned contracts без отдельного исполнителя.
- Выбирать наиболее надёжный доступный backend: документированные API/SDK/CLI и существующие file/browser/shell tools, семантический UIA, затем визуальный GUI (захват, локальный OCR/grounding, координатный ввод). Не создавать второй browser stack, ToolRegistry, skill registry или workflow engine.
- Визуальный путь обязателен для завершения плана: custom-rendered интерфейсы без UIA обслуживаются обычным разрешённым захватом и вводом. При техническом запрете или ограничениях приложения/ОС вернуть typed refusal и допустимый альтернативный способ; не обходить UAC, античит, защищённый desktop или ограничения захвата.
- Разрешения на задачу могут охватывать приложения/ресурсы, операции, режим, срок и бюджет. Не требовать подтверждения каждого обычного клика внутри разрешённого scope. Расширение scope, повышение привилегий, чувствительная внешняя передача и существенные необратимые эффекты проходят PolicyGate; локальное действие и отправка данных наружу — разные разрешения. Отмена/аварийный stop доступны в любой момент.
- Наблюдение → выбор backend/план → policy/approval → действие → независимая проверка → продолжение или результат. При неизвестном эффекте, потере цели, отсутствии прогресса или исчерпании бюджета — typed outcome, не ложный успех.

### Освоение приложений и модели

Ева обнаруживает установленное приложение и версию, исследует UIA/API/CLI и документацию, пробует операции на безопасном тестовом документе/fixture, проверяет эффект и сохраняет версионированный рецепт/skill с prerequisites, provenance и проверками. Повторное использование требует проверки версии/схемы и актуальных grants. Экран, документация, skill и модель не являются источниками полномочий. Генерируемые скрипты допускаются через существующий sandboxed execution tool с проверкой кода, scope и эффектов; не устанавливать произвольные плагины в Core. Использовать текущие capability/skill/workflow owners; расширения плана 195 опциональны и не блокируют 187.

Поддержать provider-agnostic управление на текстовых моделях, в том числе совместимых `:free` LiteRouter: локальный OCR/структурированные наблюдения, bounded delta/context, typed tool calls через gateway, детерминированные локальные последовательности, pacing/cooldown/cancel через существующий router. Vision только при подтверждённой image capability и разрешённой передаче минимального кадра; локальный vision/OCR или уточнение при отсутствии такой модели. Проверять актуальный каталог, возможности и условия провайдера, не обходить квоты и не переключаться на платную модель без разрешения. Полностью локальный маршрут возможен с подходящей моделью. Освоение навыков не означает самостоятельное изменение установленной Евы.

## Основание checkout

native_computer_use_runtime.rs и его SQLite store сохраняют metadata-only contract. ToolRegistry, PolicyGate, approvals, ReceiptRuntime, EventJournal, Supervisor/Job Object, ArtifactStore и cross-modal grounding остаются owners полномочий, lifecycle и evidence.

## Граница

ToolRegistry → PolicyGate/approval/receipt → Core coordinator → ephemeral target/observation registry → existing API/CLI/browser/file tools or isolated computer-use UIA/visual/input adapter → effect readback/postcondition verifier → EventJournal/ledger → plans 184/185 and Benchmark Matrix.

## Изменяемые контракты

- Exact window target, ephemeral observation, one-use action binding, delivery mode, approval/receipt refs and postcondition result.
- Windows adapter/coordinator lifecycle, bounded IPC projection and GUI regression fixtures; no new authority owner.

## Recovery и rollback

After possible dispatch use UnknownOutcome and never retry blindly; invalidate observations on geometry, generation or session changes. Rollback disables action admission while preserving ledger evidence; screenshot/UIA payloads remain ephemeral by default.

## Этапы

- [Этап 1 — target/observation/action/effect contracts](./187-1-core-windows-native-computer-use.md)
- [Этап 2 — Windows UIA adapter, dispatch и recovery](./187-2-core-windows-native-computer-use.md)
- [Этап 3 — ToolRegistry/policy/approval/IPC projections](./187-3-core-windows-native-computer-use.md)
- [Этап 4 — GUI regressions, package acceptance и release evidence](./187-4-core-windows-native-computer-use.md)

## Зависимости

### Блокирующие

- ToolRegistry, PolicyGate, approval, ReceiptRuntime and EventJournal/effect ledger.
- Supervisor/helper lifecycle, authenticated IPC; ArtifactStore for explicitly retained short-lived screenshots.
- Планы 184 и 185 для required trace and GUI behavioral regression evidence.

### Опциональные

- Cross-modal grounding может предложить candidate refs, но не target/effect authority.
- Local OCR/visual capture and coordinate grounding required for non-UIA interfaces; cloud vision optional. Reuse existing grounding; no separate authority.
- По плану 202 исполняющий UIA/action adapter выносится в изолированный сервис-модуль `computer-use` (`evohime-computer-use.exe`) через `evohime-service-contract`, при этом `PolicyGate`, `approvals`, `ReceiptRuntime` и `EventJournal` остаются в `evohime-core`.

## Критерии готовности

- [ ] Target identity включает process start, exact HWND/window generation и app identity; ambiguous/recreated targets refused.
- [ ] Observation короткоживущий; pixel authority one-use и инвалидируется при geometry/DPI/generation change.
- [ ] Background path не меняет foreground/focus/cursor; foreground отдельный approved mode с recheck/restoration evidence.
- [ ] Dispatch не равен success; отдельный verifier различает Confirmed/Unverifiable/SuspectedNoop/UnknownOutcome; unknown mutation не retry-ится вслепую.
- [ ] Screenshots/UI tree/text/clipboard/selectors ephemeral по умолчанию; durable только bounded refs/hashes/reasons.
- [ ] Windows E2E доказывает exact target, focus preservation, crash/cancel/recovery; canonical docs/release evidence обновлены.

- [ ] UIA и custom-rendered fixture без UIA проходят observe → click/drag/scroll/type/hotkey → verify; запуск/выбор окна, диалоги, multi-monitor/DPI, explicit foreground и безопасная остановка.
- [ ] Задача из чата проходит через несколько приложений: сбор данных из графического интерфейса и обновление тестовой панели; создание редактируемого CAD-артефакта через доступный API/fixture и проверка размеров. Реальные сторонние приложения тестируются отдельно при наличии лицензии/разрешения.
- [ ] Незнакомое приложение осваивается на безопасном примере, проверенный рецепт повторно используется после recheck; несовместимая версия отклоняется.
- [ ] Текстовый маршрут без vision и без обязательного платного fallback, включая compatible LiteRouter free fixture, проходит многошаговую задачу, rate-limit/cancel и no-progress; реальный free-provider smoke только при разрешённых условиях тарифа.
- [ ] Пользователь видит цель, режим, активное окно, действия, ожидание модели/approval, результат и причины остановки; stop проверен на обоих режимах.

## Non-goals

- macOS/Linux/Android, public daemon/cloud control plane или второй browser stack.
- Input вне разрешённого scope, скрытый global input, auto foreground escalation, обход UIPI/UAC/anti-cheat/защищённого desktop, скрытая передача данных или actuator acknowledgment как task success. Это границы безопасности исполнения, не whitelist приложений.

## Verification

Плановые gates: target/action contract tests → Windows UIA/background delivery fixtures → approval/receipt/trace/behavior integration → focused packaged Windows E2E for focus, recovery and session limits.

## Release evidence

Сохранять adapter/target-policy hashes, bounded action/effect/verifier outcomes, focus/restoration status, CI package evidence and reason codes; не сохранять screenshots, UI tree, typed text или clipboard без explicit artifact policy.

## Критерии выхода overview

- [ ] Exact target semantics, background refusal and foreground approval boundary согласованы до этапа 1.
- [ ] Plans 184/185 и Windows CI fixture strategy доступны до полного acceptance этапа.

## Исходная постановка

- [Issue #163 — Core-owned Windows native computer-use execution adapter](https://github.com/rkfsociety/EvoHime/issues/163); сохранённый номер исходной постановки, issue удаляется после публикации плана.
