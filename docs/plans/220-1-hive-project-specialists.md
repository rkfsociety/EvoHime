# 220.1 — Контракт и хранение постоянных специалистов

Статус: В исходниках: схема журнала 192, точные канонические ревизии, CAS, защищённые квитанции и долговечная резервация. Проверка CI ожидается.

Blocking: [220.0](./220-0-hive-project-specialists.md), существующие project registration, SQLite migration, durable profile/assignment identities. Optional: точное согласование модели с 214; не создавать отдельное хранилище моделей.

## Контракт и изменения

1. Data: расширить PersistentAgent типизированной optional HiveManualSpecialist metadata (origin manual, exact project binding digest, role_kind/назначение, priority, model config backend/model/effort/route ref, при необходимости skills). Stable opaque UUID id и уникальный per-agent profile id; revision/hash неизменяемые, lifecycle используем существующий. Название в PersistentAgent.name; полноценные индивидуальные инструкции в существующем AgentRoleProfile objective/strategy/constraints или optional instructions с backward-compatible serde omission. Legacy хеш старых records сохранить; нельзя добавлять обязательные serialized fields так, чтобы invalidировать старую историю. Для manual профиля — canonical validation, ограничения размера, bounded priority, только AI. Exact Project scope, project ID и binding digest registered root, не текущий leased path. Повторный register того же ID с другим path не усыновляет данные. Не удалять legacy dynamic records, не принимать их за manual: потерянную инструкцию восстановить невозможно.

2. Storage: agent_role_profiles_store.rs + persistent_agent_registry_store.rs + Core domain wrapper: atomically persist profile revision + agent revision + indexed project membership в одной SQLite транзакции с expected current revision, project binding CAS и согласованной immutable history. Не вызывать две существующие независимые транзакции и не игнорировать errors. Stable id/history and reference hash проверяются до publish, failure rollback. Exact scope index/list with bounded pagination or explicit per-project cap; глобальный first32/256 не должен приводить к false 'no specialist'. Проверить migration rollback, старые records открываются без смены хешей. Pause/retire вместо delete history; revision updates меняют будущие assignments, не текущий snapshot. Отзыв project permissions/pairing должен прекращать/блокировать новые risky operations даже у старого pinned run.

### Инварианты

- Фактическим владельцем записи является зарегистрированный проект, а не произвольное имя, текст задачи или путь текущего worktree. Список по exact project binding, без prefix match. Сохранение через authoritative Core и одну транзакцию; ревизия строго монотонная, stale изменение отклоняется. Стабильный ID не меняется при переименовании, имя не является authority.
- Тип специалиста — конечный канонический role kind или явно зарегистрированный owner-defined role slug, сопоставляемый по точному ID. Имя отображения не используется в качестве ключа выбора. Приоритет — bounded целое число (согласовать шкалу 0–100), величина выше означает предпочтение, а не разрешение на действие. Дубли типа допустимы, дубли ID недопустимы.
- Сохранённая instruction не включает credentials, endpoint secret или расширение прав; использовать ограничения уже существующего профиля, с отдельной проверкой размера. Пустая настройка модели/effort означает явное наследование действующего разрешённого выбора, а не произвольное значение.
- Приоритет, имя, instruction, model/effort, role, lifecycle и project scope пересчитываются только в новой ревизии. Отделить происхождение manual от transient dynamic; старые динамические записи не превращать в ручных специалистов автоматически.
- Пауза/retire исключают новые задания и сохраняют историю, отмена активной работы — отдельная существующая операция. Операция изменения записи не запускает модель и не включает автономность.

## Recovery, rollback, verification

A. Storage/regressions: create/revise valid manual agent, durable read after restart, stale CAS conflict, fault between profile/agent save rolls both back, tampered hash invalid, legacy readable and not selected as manual, 257+ records in other projects and prefix A vs A-B cannot hide/leak suitable agent, path changed blocks old specialist until explicit reconfigure; no raw secrets in projections.

Миграция additive, повторная и идемпотентная; WAL/transaction race, crash между profile и agent revision, неверный hash или ошибочный scope должны приводить к откату обеих частей или явному недоступному состоянию. После rollback прошлые данные и история не уничтожаются, новые записи не допускаются автоматически через старый несовместимый reader. Если конкретный старый путь небезопасен, fail closed. No UI/runner activation на этом этапе.

## Release evidence

- [ ] Фактические fixture schema и migration, старые записи восстановлены без изменения старых хешей.
- [ ] Тесты Core/storage: CAS/revision conflicts, exact scope, атомарность, одновременное изменение, recovery/retire, 257+ чужих записей, проект A vs A-B.
- [ ] Проверка отсутствия сгенерированных запусков или изменений разрешений при сохранении; exact SHA/module versions/CI. Scope и невалидные данные не публикуются как готовая функция.
