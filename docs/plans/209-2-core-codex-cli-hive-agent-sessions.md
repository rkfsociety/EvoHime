# План 209.2 — Core-owned app-server runtime, permissions и recovery

## Цель

Запускать Codex app-server threads из Core для Hive assignments с теми же
границами разрешений и lifecycle, что и у остальных child agents.

## Runtime

- Выбрать один владеющий app-server процесс под Core/supervisor lifecycle.
  Перевести получение модели/лимитов оболочкой на Core snapshot/IPC либо
  доказать безопасный совместный lifecycle до сохранения текущего Electron
  app-server owner.
- Реализовать bounded JSON-RPC client: initialize/initialized, request IDs,
  concurrent responses, notifications, UTF-8/line limits, backpressure,
  cancellation, process exit и явные unavailable/version errors.
- Новое assignment создаёт Codex thread с закреплёнными model, canonical cwd,
  sandbox/approval settings и task instructions; follow-up/retry того же
  assignment делает `thread/resume` с сохранённым thread ID.
- Каждый agent tool call проходит Core-hosted bridge. До dispatch Core
  проверяет trusted task context, role/depth, grants subset, project
  permissions, approval policy, active lease, workspace root и cancellation.
  Ни prompt, ни renderer не могут задать произвольный tool/command/scope.
- Hive delegation передаётся через Core-owned `hive_delegate_agent`; дочерняя
  задача получает отдельный typed assignment и отдельную Codex session.
- Публиковать normalized lifecycle events: session starting, turn started,
  assistant delta, tool/activity start/end, approval wait, turn completed,
  failed/interrupted. Raw transport messages не прокидывать.
- Текущая задача завершается по `turn/completed.status`; cancellation отправляет
  interrupt, ждёт bounded confirmation и фиксирует итоговое состояние.
- После Core restart: resume только при подтверждённом thread/turn state;
  завершённый thread не запускается повторно, active/interrupted outcome
  сверяется через app-server, неизвестный side effect остаётся
  `unknown_outcome`/`recovery_required`.
- Использовать только allow-listed environment и штатный Codex CLI login.
  Core не читает Codex credentials и не передаёт ключи EvoHime в CLI.
- Отключить silent fallback: Codex unavailable/quota/protocol error завершает
  только Codex route типизированным результатом.

## Вероятные точки изменения

- новый Core module для Codex app-server lifecycle/client, без распухания
  `core_agent.rs`;
- Core route/child executor и `HiveTaskDispatchRequest` handling;
- supervisor/process shutdown, Core journal/checkpoint и startup recovery;
- Codex settings/status IPC: Electron main больше не владеет независимым
  execution runtime.

## Проверки

- Fake app-server с deterministic JSON-RPC/notification fixtures покрывает
  handshake, request multiplexing, malformed/oversized frames, timeout,
  process exit, cancellation, resume и завершённый turn.
- Два одновременных агента одной роли имеют независимые thread ID, prompts,
  events и terminal states.
- `PermissionDenied`, root escape, stale lease, profile mismatch и отсутствующий
  approval не достигают tool bridge.
- Restart между thread creation, turn dispatch и turn completion не создаёт
  дублирующий side effect или ложный success.
- Недоступный Codex/app-server не выбирает API fallback и не записывает секреты.

## Recovery и rollback

После потери transport выполняется ограниченная state reconciliation по
сохранённому thread ID. Не повторять `turn/start`, пока app-server не подтвердит
предыдущий turn как отсутствующий/завершённый. На неясном outcome оставить
задачу для явного разрешения Core/родительского агента. Откат backend setting к
`model_gateway` блокирует новые Codex turns, но не удаляет session metadata.

## Gate этапа

- [ ] Все Hive tool effects проходят существующие Core checks.
- [ ] Каждому assignment соответствует отдельный Codex thread.
- [ ] Cancellation, restart и ambiguous outcomes не ведут к duplicate dispatch.
- [ ] Core является единственным owner session lifecycle или подтверждён
      безопасный альтернативный owner.

## Зависимости

Блокирующие: этап 1; app-server thread lifecycle и notification API;
authenticated Core IPC; доступ к tool registry и typed child context.

## Проверка установленного протокола 26.12.2026

Локальный Codex CLI 0.179.0 на Windows: официальный
`app-server generate-json-schema --experimental` подтвердил
`ThreadStartParams.isolatedDynamicTools` — свежая ephemeral-сессия без
наследуемых инструкций, MCP и built-in tools. `ThreadStartResponse` должен
явно подтвердить `isolatedDynamicTools: true`; старый сервер может проигнорировать
неизвестное поле. `ThreadResumeParams` не предоставляет такой режим; официальный
[описанный контракт](https://github.com/openai/codex/blob/main/codex-rs/app-server/README.md#isolated-dynamic-tools-experimental)
отклоняет resume изолированной сессии. Поэтому постоянное возобновление
после потери процесса не заявляем и не заменяем обычным unrestricted thread.
Первый рабочий режим должен иметь отдельную живую ephemeral thread на
назначение, а identity/checkpoint сохранять Core; при потере подтверждённого
состояния — recovery_required, никаких автоматических повторных эффектов.
Постоянные изолированные threads — открытый критерий плана до появления
поддерживаемого безопасного API. Мост инструментов Core и тесты остаются
обязательными.

### Проверка совместимости 26.12.2026 и кандидат реализации

На установленном Windows CLI 0.179.0 подтверждены штатный ChatGPT account/read, опубликованная модель и допустимый effort, явный `ordinaryUsageAllowed=true`, `hasCredits=false`, `unlimited=false`, отсутствие spend-блокировки, создание пустой `isolatedDynamicTools=true` ephemeral thread с `environments:[]`, точной моделью, `approvalPolicy=never`, `modelProvider=openai` и read-only sandbox. `thread/unsubscribe` завершился успешно. Не запускались модельные turns, tools или проектные операции; расход модели не проверялся.

Кандидат Core владеет единственным ограниченным JSON-RPC transport, проверяет identity и изоляцию до отправки проектного контекста, передаёт лишь preflighted динамические инструменты в существующий Core dispatcher, сохраняет состояние назначения и не восстанавливает неизвестные эффекты. Отдельный допуск по включённому лимиту подписки не использует API ключи, его проценты или резервный API маршрут. Если дополнительные credits доступны или их состояние неизвестно, автоматический запуск запрещён: обычный лимит до начала turn не гарантирует, что внутренний цикл не исчерпает его. Выбор исполнителя в Улье проверяется на Core перед сохранением. При прерывании связи сессия требует сверки; durable resume не заявлен. Реальные turns и конкурентная доставка ещё требуют CI и живой приёмки.

## Кандидат проверки в CI

До thread/start сохраняется намерение назначения. Повторный запуск после неизвестного исхода блокируется долговечной записью и живой блокировкой того же назначения. Обычный отказ или тайм-аут создания потока переводит только его в recovery_required; запоздалый ответ сопоставляется по ID и отбрасывается без остановки соседнего потока. Подтверждённое нарушение изоляции по-прежнему немедленно закрывает общий клиент. Тесты моделируют оба случая, поздний ответ и повтор после открытия журнала. Это не доказательство восстановления реального изолированного Codex thread; открытые критерии и фактическая проверка app-server сохраняются.
