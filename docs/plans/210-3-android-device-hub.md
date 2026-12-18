# План 210.3 — Android UI, чат, голос и Улей

Blocking: 210.1–2, typed portable bridge. Optional: 194/195; Hive execution только при наличии безопасного shared contract.
- Экран «Устройства» в общей стилистике Евы: список, transport, trust, online/last seen, capabilities, активная задача, журнал; никаких фиктивных online. Добавление вручную, обнаружение, QR/fingerprint pairing, системный permission flow, отзыв.
- Карточка устройства: безопасные действия, scope/срок разрешения, подтверждение расширения прав, stop, состояние результата и причина отказа. Чат и голос используют те же tools, не отдельный исполнитель; голос не обходит approval.
- Android Java/JNI typed bridge с bounded payloads; UI не владеет credentials или policy. Foreground service только подходящего типа и при допустимом lifecycle, видимое уведомление, соблюдение ограничений версии Android; не обещать постоянное фоновое выполнение.
- Улей: устройство как ресурс с capability projection; task-scoped grant, агент/сессия/lease, отзыв при завершении. Не создавать отдельный Hive runtime на Android ради этой функции; при отсутствии интеграции отображать unavailable.
## Recovery / rollback
После process death восстановить только metadata и проверяемые read-only операции; pending mutations сверить, не replay. UI stop/revoke доступны независимо от модели. Feature flag скрывает действия, не журнал.
## Verification / release evidence
UI fixtures pairing/denial/offline/unknown/cancel, lifecycle recreation, accessibility, chat/voice parity, agent isolation. Скриншоты UI без секретов, bounded event traces.

## Общие ограничения
Core/portable runtime владеет политикой, состоянием и результатом; Android Java/JNI — адаптер ОС, UI — проекция. Не создавать второй ToolRegistry, scheduler, approval engine или model gateway. Использовать существующие контракты по мере доступности на Android; отсутствующий portable gate означает unavailable, не обход. Только собственные или явно авторизованные устройства. Не требовать root, не обходить системные разрешения. Модель и провайдер не переключаются автоматически.
