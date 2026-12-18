# План 210.1 — Контракты, реестр и полномочия

Blocking: 210.0, portable policy/approval/storage. Optional: 195.
- DeviceId — стабильный локальный UUID плюс проверенная криптографическая identity; IP/MAC/USB path не являются полномочиями. Endpoint, transport, capabilities, generation, last_seen, trust state, schema version. Discovery candidates отделены от paired devices.
- Typed DeviceAction: device_id, capability_id, bounded args, task/session/agent identity, deadline, idempotency key, expected generation, approval ref. DeviceObservation: freshness, provenance, redacted payload. DeviceEffect: confirmed, refused, unavailable, suspected_noop, unknown_outcome, cancelled; ack не success.
- Grants: device, operation, scope, expiry, budget, principal; deny by default, отдельные grants для чтения, изменения, передачи данных, физического воздействия. Делегирование Улья только сужает scope. Отзыв и emergency stop проверяются перед dispatch.
- Секреты в Android Keystore/защищённом хранилище, в SQLite только refs; pairing с проверкой fingerprint/QR и подтверждением на целевом устройстве. Не хранить секреты в промптах, логах или UI. Версионированная миграция и bounded journal.
## Recovery / rollback
Отзыв, смена identity и generation инвалидируют grants/observations; миграция транзакционная, rollback отключает execution без потери evidence.
## Verification / release evidence
Schema, migration, malformed input, expired grant, cross-device/agent isolation, replay, revocation tests; hashes и reason codes без credentials. Gate: ни один адаптер не исполняется без проверенного grant.

## Общие ограничения
Core/portable runtime владеет политикой, состоянием и результатом; Android Java/JNI — адаптер ОС, UI — проекция. Не создавать второй ToolRegistry, scheduler, approval engine или model gateway. Использовать существующие контракты по мере доступности на Android; отсутствующий portable gate означает unavailable, не обход. Только собственные или явно авторизованные устройства. Не требовать root, не обходить системные разрешения. Модель и провайдер не переключаются автоматически.
