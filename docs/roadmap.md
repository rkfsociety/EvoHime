# EvoHime — roadmap

Обновлено: 2026-12-11.

Это краткая продуктовая карта, а не список отдельных задач. Исполняемый порядок
находится в [`development-plan.md`](development-plan.md), подтверждённое
состояние — в [`current-state.md`](current-state.md), а детализация очереди — в
[`plans/README.md`](plans/README.md).

Текущая активная очередь содержит незавершённые implementation contracts
`184–188`, `193–195`, `203`, `205` и `208–209`.

## Текущий продукт
EvoHime — один локальный Windows-клиент Ева, распространяемый через постоянный
`EvoHime-Setup.exe`. Пользователь выбирает workspace, чат, provider и model;
получает поток событий и approval в Electron shell. Core и supervisor остаются
внутренними компонентами.

## Направления

### 1. Reliability и security hardening
- улучшать отображение approval, recovery и bounded rollback evidence;
- развивать credential, backup/restore и diagnostic UX внутри текущих границ;
- поддерживать authenticated Core startup, single-instance и Job Object checks;
- проверять upgrade path на поддерживаемых Windows 10 и Windows 11;
- развивать agent loop guardrails, bounded delegation и evidence-backed
  session recall поверх существующих Core owners (план 193).

### 2. Desktop quality и совместимость
- сохранять Electron/Core IPC tests для каждого изменения протокола;
- поддерживать package, installer, update-gate и fault-recovery smoke checks;
- сохранять bounded logs, event replay и retention без возврата web runtime;
- выполнять informative ARM64/Insider runs без изменения базового x64 release scope;
- добавить Background Jobs Control Center как UI-проекцию существующего
  durable execution plane (план 194).

### 3. Модели и Улей
- Автоматически подбирать лимиты запросов с независимым учётом для чатов
  и Улья, сохраняя ручные настройки (план 208).
- Добавить Codex CLI как отдельный вариант для Улья с изоляцией заданий,
  проверкой прав и восстановлением сессий (план 209).

### 4. Модульные релизы компонентов
Компонентный манифест, выборочная транзакция, UI bundle и recovery являются
текущим базовым контрактом поставки; детали описаны в
[`architecture.md`](architecture.md), а проверки — в [`release-evidence.md`](release-evidence.md).
Микроядерная декомпозиция из плана 202 закрыта и описана в
[`architecture/core-services.md`](architecture/core-services.md). План 203
продолжает перенос фактического исполнения в сервисы и удаление дублирующей
логики из `evohime-core`; Core сохраняет владение состоянием, разрешениями и
побочными эффектами.

Развивать declarative capability descriptors и workflow composition поверх
существующих ToolRegistry, Capability/Skill Registry, workflow runtime и
component updater (план 195). Произвольное динамическое исполнение plugins
в scope не входит.

Этот контракт не разрешает удалённый control plane, автоматический
self-repair, обход approval или изменение установленного клиента.

## Ограничения roadmap
- локальный Windows-first release остаётся базовым продуктом;
- новые provider adapters и дополнительные платформы не становятся
  блокирующими для базового пакета без отдельного принятого решения;
- история закрытых планов хранится в release evidence, а не дублируется здесь.

## Release workflow
1. Push или pull request запускает модульный workflow и быстрые проверки
   затронутых областей.
2. Центральный `module-router` dispatch’ит workflow затронутых модулей и
   быстрый web-installer workflow; native package acceptance остаётся только
   ручной диагностической проверкой и не входит в release path. Результат
   фиксируется в `release-evidence.md`.
3. Единственный release `installer` обновляется после зелёных module и
   compatibility gates; новые версионные теги текущим циклом не создаются.
4. Локально выполняются только статические проверки. Сборки и тесты проходят в GitHub Actions.

Карта workflow и команды проверки находятся в [`../AGENTS.md`](../AGENTS.md) и
`.github/workflows/`.

### Android: общий модульный runtime
- Устранить дублирование gateway, каталога и тарифов (первый этап Android 0.0.66).
- Подключить переносимый транспорт существующих сервисных модулей, общий Core
  coordinator, provenance/usage ledger, router policies и Hive dispatch; удалить
  параллельную доменную логику после подтверждения эквивалентности.
- Границы и последовательность переноса: [core-services.md](architecture/core-services.md).
- Android 0.0.71: ограниченный модельный цикл перенесён в Core portable_agent;
  далее интегрировать общий жизненный цикл задач, память и workflow/Hive.
- Android 0.0.72: общие заметки и ranking RAG, foreground lifecycle Workflow,
  восстановление сохранённого запроса без автоматического replay. Полный
  workflow runtime, checkpoint/resume и Hive dispatch остаются открытыми.

- Android 0.0.78: четыре ограниченных бюджета (15/50/100/200 шагов),
  предупреждение перед исчерпанием, сохранение незавершённого GitHub-плана
  в журнале чата и явное продолжение `/continue` с проверкой аккаунта,
  цели и HEAD. Повторная финализация и актуальное разрешение обязательны.
  Автоматическое возобновление после аварийного прерывания и сжатие
  контекста переносимого цикла остаются открытыми.

- Android 0.0.79: готовый план сохраняется отдельно от незавершённого,
  повторная проверка/публикация привязана к исходному чату, запросу,
  аккаунту и проекту; новый явный review без повторного вызова модели.
  OAuth запрашивает `workflow`, причины отказа сохраняются как безопасные коды.

- Android 0.0.80: read-only Actions API в существующем GitHub-адаптере,
  раздельные ограниченные страницы запусков, заданий, шагов, логов и
  аннотаций; переход по подписанной ссылке без токена аккаунта.
  Карточка опубликованного коммита проверяет CI по SHA и предлагает
  явный следующий запрос для исправления ошибок. Автоматический цикл
  ожидания и исправления после push с общим бюджетом остаётся открытым.

- Android 0.0.81 / Core 0.0.000768: ручной профиль бюджета удалён из Android;
  portable_agent расширяет внутренний бюджет 15/50/100/200 шагов только
  при новых успешных наблюдениях, не меняя права или ограничения провайдера.
  Шесть раундов без прогресса и абсолютный потолок останавливают задачу.
  Сохранённый незавершённый план доступен через карточку чата, включая
  повторное открытие; /continue сохранена как совместимый внутренний запрос.
  Полная калибровка лимитов провайдера (план 208) остаётся отдельной задачей.
