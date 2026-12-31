# План 221. Подписанный API обычных чатов, целей и задач

Статус: **будущая реализация**. Постановка 31.12.2026 по согласованному сравнительному аудиту Factory AI. Реализацию не начинать без отдельной задачи и свежей сверки checkout/CI. Текущие отдельные API/goals fixes не откладывать до закрытия всего плана.

## Цель и исходная основа

Внешний агент через официальный локальный MCP-клиент работает с обычными зарегистрированными проектами и чатами в явно выданной области: узнаёт текущие задачи/цели, выбирает реально доступный маршрут и режим, создаёт нормальный чат, отправляет сообщения, управляет точным lifecycle. После обрыва видит реальный результат и не повторяет эффекты. Аналог — документированные [Factory Sessions API](https://docs.factory.com/api-reference/sessions), [TypeScript SDK](https://docs.factory.com/sdk/typescript) и [Stream JSON-RPC](https://docs.factory.com/droid-exec/stream-jsonrpc-reference); использовать идеи разделения session/turn и наблюдаемости, не копировать облако, хранение транскриптов или биллинг.

На исходниках bfbc5c447 существуют Core signed dispatcher, project creation, ordinary chat lifecycle/tasks/followup, обычная очередь, GoalStore, CLI protocol и MCP adapter: crates/evohime-core/src/ipc_bridge_local_assistant.rs, ipc_bridge_local_assistant_chat.rs, ipc_bridge_local_assistant_project_create.rs, ipc_bridge_local_assistant_chat_lifecycle.rs, ipc_bridge_local_assistant_tasks.rs, ipc_bridge_local_assistant_followup.rs, ordinary_chat_turn_queue.rs, conversation_event_log.rs, goal.rs; crates/evohime-cli-protocol/src/local_assistant.rs; scripts/local-assistant-mcp.mjs; desktop/evohime-electron/src/main/local-assistant-ordinary-tasks.ts и local-assistant-chat-lifecycle.ts. Действующие owner/transport contracts: [local-assistant-bridge](../architecture/local-assistant-bridge.md), [MCP client](../architecture/local-assistant-mcp-client.md), [ordinary-chat-turn-queue](../architecture/ordinary-chat-turn-queue.md), [ordinary create transport](../architecture/local-assistant-mcp-ordinary-create-transport-contract.md). Проверить актуальность исходного состояния и реально поддержанные операции перед правкой; наличие кода не доказывает live acceptance.

## Границы и контракт

- Один existing authenticated IPC + CLI + официальный MCP adapter. Core владеет admission, задачами, целями, permissions/receipt; Shell владеет зарегистрированным проектом и представлением списка чатов. Не открывать raw SQLite/named pipe, внутренние shell command, произвольную сеть, снимки/содержимое чужих задач или секреты. Core registration не равно доказанной живой Shell membership; удалённые/перемещённые/недопущенные проекты исключены с exact canonical identity либо typed unavailable.
- Отдельно read-only метаданные от write/lifecycle/control. Свежая capability negotiation и явный scoped grant (полный доступ одним переключателем включает только перечисленные реально поддержанные операции; прежние grants не расширяются). Отзыв/истечение для новых операций, drift ревизии отклоняется. Режим MCP не равен режиму инструментов задачи.
- Порядок: signed project/chat/task/goal projection с точными IDs/status/cursor → создание проекта/чата с pinned backend/model/effort/PermissionMode из проверенного каталога → запуск/очередь/следующее сообщение → безопасная остановка и архивирование/удаление заявленных чатов, ответы на approval только через существующие владельцы при точном запросе и полномочии. Если backend/режим отсутствует, typed unavailable, не route fallback. Полный доступ не обходит Core security gates. Удаление активной/неопределённой задачи не разрешено автоматически.
- Не расширять existing paid route автоматически, не делать платные пробные запросы. Не путать task_completed с успешным terminal_status; partial, budget_exhausted, failed, cancelled, pending, unknown, stale и недоступность сохраняются в Core и клиенте.

## Зависимости и этапы

Blocking: действующий signed grant/nonce/receipt, owner scope и lifecycle ordinary queue, Core GoalStore/journal, authoritative project admission; для каждого write slice — существующая проверенная permission/approval/receipt связка. Не откладывать полезный read-only до закрытия несвязанных планов. Optional (не blocking): 193 (typed reasons), 194 (background read model), 208 (наблюдаемые лимиты), 209 (native session owner), 216/218 (граф и его проекция), 220 (отдельный Hive specialist scope). Не делать план 221 блокирующей зависимостью ранних номеров.

1. [221.1](221-1-signed-ordinary-session-task-control.md) — контракты и storage.
2. [221.2](221-2-signed-ordinary-session-task-control.md) — admission, lifecycle и recovery.
3. [221.3](221-3-signed-ordinary-session-task-control.md) — typed IPC/CLI/MCP, UI consent.
4. [221.4](221-4-signed-ordinary-session-task-control.md) — сквозные CI и живое принятие, release/закрытие.

Критерий overview: один существующий владелец каждой операции и место отказа; compile-only/metadata-only не равно write execution, нет гонок/дублей. При откате выключить новые endpoint capabilities, сохранить grants/revocations, tasks, receipts и tombstones, legacy API не повышает права. Evidence в доменных файлах local-assistant, [current-state](../current-state.md) и [release-evidence](../release-evidence.md) только после проверки. Новая сеть, облачная синхронизация, второй реестр/оркестратор и копирование Factory не входят.
