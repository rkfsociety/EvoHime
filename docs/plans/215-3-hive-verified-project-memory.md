# 215.3 — Typed projection: понятная актуальность и выбор источников

Blocking: [215.1](215-1-hive-verified-project-memory.md),
[215.2](215-2-hive-verified-project-memory.md), подтверждённые storage/
runtime semantics, authenticated Core IPC и generated transport
bindings для изменяемых полей. Optional: 193.3 (общий context/query
inspector), 213 (оформление существующей панели), 209.3
(совместимая проекция adapter session). Не ждать несвязанных
дизайнерских изменений. Ни один клиент не перечитывает напрямую
SQLite, файловую систему или model provider.

## Scope и изменяемые контракты

Переиспользовать существующие Core memory/context projections,
`ipc_bridge_memory_capabilities.rs`,
`memory_views_and_adaptive_recall.rs`,
Context Inspector / project memory views и соответствующий Hive view
(`ipc_bridge_hive_state.rs`, существующее типизированное IPC/контракты).
При необходимости добавить небольшой versioned read-only projection
в уже существующий ответ, а не новый источник UI state. Реальное
владелец состояния — Core/domain owner; Hive передаёт только
подтверждённое совместимое состояние через общий контракт.
Старый клиент игнорирует additive поля, старый Core без них —
`unknown/unavailable`, не фиктивные нули или «память готова».

Projection по выбранному authenticated project/view и exact task
(при наличии): компактное state, подтверждённые source/record counts,
pending/stale/partial/omitted/conflict counts, последняя дата
наблюдения и basis/revision digest prefix, причины недоступности/
изменения, фактическое количество переданных evidence refs, budget
used/estimate с единицами и origin, безопасные opaque source links
к уже доступному пользователю evidence/inspector. Не раскрывать
raw prompt/response, raw source body, полный журнал, absolute paths,
credentials, provider account/thread/turn ID, hidden reasoning или
информацию другого проекта. Не показывать секретный/запрещённый
даже через title или count чужого scope. Reason codes локализовать,
не выдавать stack traces пользователю. UI не меняет confidence/
freshness/ACL, не объединяет facts по тексту и не рассчитывает
предполагаемый результат из количества записей.

## Пользовательский сценарий (RU/EN)

- В одной существующей секции проекта/памяти отобразить
  «Память проекта» / “Project memory”: актуальна, частична,
  требуется обновление, недоступна, проверка выполняется.
  Одна компактная строка с датой/привязкой ревизии и кратким
  пояснением «не всё обследовано»/«изменились источники».
  Знаки статуса относятся к фактически подтверждённому
  состоянию Core, не к анимации.
- Для текущей задачи — «Что использовано»: только разрешённые
  source refs/тип доказательства, что проверено и что ожидает
  проверки; по раскрытию перейти в существующий inspector
  точной задачи/источника. Если source был исключён из-за
  свежести, permissions или budget, пояснить причину без
  показа содержимого и без раскрытия чужого scope.
  Не дублировать полную память или создавать ещё один таб
  «память агента».
- Изменение проекта/branch/current task очищает устаревшую
  проекцию сразу; поздний IPC snapshot с другим binding/
  revision/generation игнорируется. Активные задания продолжают
  использовать только свой закреплённый evidence packet,
  пока Core не отвергнет его freshness; UI не перепривязывает
  работающего агента. Нет автоматического повторного Survey при
  раскрытии Inspector или открытии окна.
- Если уже существует разрешённое действие просмотра, подтверждения,
  отклонения, забывания, обновления evidence, переиспользовать
  его authenticated handler, current scope и ожидаемую revision.
  ACK доставки ≠ durable mutation. Никаких новых команд
  удалить/записать источники или разрешения из renderer,
  автоматического фонового чтения содержимого либо изменения
  модели/лимитов. При отсутствии реальной возможности показать
  unknown/unavailable, а не кнопку-пустышку или обещание.
- Для Windows/Android адаптировать имеющиеся surfaces
  без дублирования logic; если соответствующая backend/IPC
  поверхность недоступна на платформе, это явно отмечается,
  не считать поддержку выпущенной. Поддержать compact width,
  видимые подписи, keyboard access, touch, корректную смену
  локали и стабильность отображения при обновлении.

## Recovery, rollback, verification

При timeout/stale snapshot/Core unavailable показывать фактическую
недоступность; не сохранять предыдущую чужую projection в UI cache,
не показывать pending запись как verified. Rollback скрывает
новые additive поля/представление, не удаляет память, не меняет
policy/permissions и не вызывает повторную работу.
Если старый Core не передаёт readiness, UI остаётся прежней
безопасной проекцией, а не выдумывает новый статус.

Tests:
- authenticated scope/view/task mismatch, secret/hidden raw bodies,
  denied/partial/unavailable, malformed/oversize metadata,
  legacy compatibility, one late snapshot from other project,
  partial count and data freshness from actual Core state.
- RU/EN строки, compact desktop/mobile layout, switch project/branch,
  restart, stale/conflict/empty, omissions and budget estimates
  labeled, no UI reads/write to SQLite/filesystem; раскрытие
  не запускает Survey и не выдаёт новую память за принятую.
- Если менялась Android surface, отдельно CI Android; если нет —
  честно оставить неподдерживаемый новый UI/route за пределами
  поставки. Build/test only CI по [AGENTS.md](../../AGENTS.md).

Release evidence: contract/version and schema/IPC compatibility,
typed projection fixtures, exact SHA, CI results, redacted
approved screen evidence RU/EN, отсутствие лишнего чтения/эффекта
при раскрытии; no private data/public transcript.

## Критерии выхода

- [ ] Актуальная и неполная память различимы, источники и
  ограничение контекста понятны; ни одного нового владельца данных.
- [ ] IPC и UI отображают только подтверждённый scoped result;
  legacy/unavailable/late results безопасны.
- [ ] Сборки и тесты затронутых клиентов зелёные; фактическая
  пользовательская приёмка и сравнение — 215.4.
