# 222.1 — Контракт и durable identity

Статус: запланировано.

Проверить нынешние pulse_boundary.rs, observation.rs, external_pulse.rs и фактическую durable boundary. Переиспользовать каноническую запись сигнала/назначения и существующий journal/outbox. Зафиксировать scoped identity project + normalized signal kind + relevant source fingerprint + revision, canonical digest и версию; не считать разные проекты дубликатами. Повтор того же ID с другим digest — typed conflict. Политика TTL/retention не должна уничтожать живые/неопределённые записи; bounded garbage collection только завершённых записей.

Переиспользовать правила task_checkpoint.rs, task_ownership_lease_fencing.rs и owner_effect_coordinator.rs; reservation → dispatched → confirmed | rejected | uncertain; CAS и receipt привязаны к той же попытке и владельцу. Не записывать содержимое промптов, секреты и чужие идентификаторы; хранить только необходимый редактированный scope и проверки.

Приёмка: повтор сигнала с одинаковой идентичностью даёт прежнюю запись; новый fingerprint допускает новый сигнал; другой digest и чужой scope отвергаются; миграция и downgrade описаны без потери действующих записей. Не допускать два независимых источника состояния.
