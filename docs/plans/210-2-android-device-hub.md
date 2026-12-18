# План 210.2 — Transport adapters и runtime

Blocking: 210.1; Windows GUI зависит от 187. Optional: 194/195.
- Единый adapter contract discover/connect/observe/execute/verify/cancel/close; bounded concurrency, timeouts, backpressure, per-device lease/fencing, typed errors. Сначала mock, затем LAN SSH и authenticated Windows companion, USB serial.
- SSH host-key pinning, ключи без паролей в модели; команды ограничены grants, никаких скрытых shell escalation. Windows companion использует существующий Core/187, не публикует desktop IPC напрямую; mutual authentication, replay protection, version negotiation, local consent.
- Android NSD/mDNS только в разрешённой сети; ручной endpoint fallback; без широкого сканирования. HTTPS/MQTT TLS с проверкой identity; локальный cleartext не включать глобально. Защита от SSRF, DNS rebinding и неожиданных redirect.
- USB Host API: feature detection, per-device permission, attach/detach, serial class allowlist; BLE runtime permissions по API level, GATT capability mapping. ADB только явно включённая пользователем отладка и pairing, без обхода RSA/системных ограничений.
- Второй этап: MQTT topics ACL, Home Assistant/принтер API, ESP32 typed serial/BLE, WOL с отдельным readback. Для нагрева, движения и других физических эффектов — безопасные пределы, interlocks и подтверждение опасных операций; не обходить firmware safety.
- PortableToolHost: canonical tool ids device_list, device_observe, device_execute, device_cancel (предварительные, проверить коллизии), typed schemas и policy до вызова. Не давать модели raw sockets/credentials. Android OS bridge выполняет только проверенный запрос.
## Recovery / rollback
Disconnect, sleep, process death, USB detach: закрыть lease, не повторять mutation после неопределённого эффекта; reconnect требует identity recheck. Disable per adapter, stop closes session, не обещает отменить уже выполненный физический эффект.
## Verification / release evidence
Mock transport, timeout, malformed frames, replay, cancellation, disconnect-after-dispatch, permission denial, TLS mismatch, concurrency; hardware acceptance отдельно. Фиксировать версию адаптера, outcome и verifier.

## Общие ограничения
Core/portable runtime владеет политикой, состоянием и результатом; Android Java/JNI — адаптер ОС, UI — проекция. Не создавать второй ToolRegistry, scheduler, approval engine или model gateway. Использовать существующие контракты по мере доступности на Android; отсутствующий portable gate означает unavailable, не обход. Только собственные или явно авторизованные устройства. Не требовать root, не обходить системные разрешения. Модель и провайдер не переключаются автоматически.
