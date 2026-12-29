# Закрытая подготовка Core lifecycle отдельного разрешения записи

Внешний write endpoint, выполнение файловых инструментов и разрешение
на запись **не доступны**. Внутренний модуль
`ipc_bridge_local_assistant_write_grant.rs` не подключён к dispatcher и
не объявляет capability. Требует отдельный storage prerequisite и
доверенный owner Main snapshot, описанные в предыдущих этапах.

## Core-owned ревизия политики

Authority revision независима от эпохи Shell и от CAS-ревизии разрешения
конкретного подключения. Core сохраняет exact нативную регистрацию,
lineage/epoch/digest и факт активности в закрытой таблице. Уже встреченные
lineages сохраняются без вытеснения. Повтор старого снимка после revoke,
снижение или повтор эпохи с изменённой политикой и возвращение ранее
заменённой lineage отклоняются. Явное подтверждение новой lineage
допустимо только однажды; ограничения ёмкости приводят к отказу.

При изменении политики Core атомарно увеличивает authority revision и
превращает прежние разрешения всех подключений к этому проекту в
tombstones. Текущее подтверждаемое подключение получает новое разрешение
в той же транзакции. Совпадающая активная политика может использоваться
несколькими отдельно подтверждёнными подключениями. Отзыв конкретного
подключения не затрагивает остальные. Отзыв всей политики действует
даже при забытом или недоступном проекте, но требует проверенного owner
socket и точного CAS по предыдущей authority revision/digest.

## Owner consent

Внутренний prepare проверяет активный parent full-control + ordinary
tasks grant, нативную регистрацию и текущие ревизии. Возвращает
метаданные точного fingerprint, проекта, scope и срока для будущего
нативного подтверждения. Одноразовый challenge (90 секунд максимум,
64 экземпляра) связан с owner socket generation и client identity,
точным подключением, native ID/version/digest и двумя CAS revisions.
Restart инвалидирует неподтверждённые challenges.

Confirm принимает только тот же проверенный owner socket, с явным
consent, exact challenge/fingerprint/expected revisions и снимком
policy. Core сам проверяет SHA-256 канонического формата, режим full,
актуальную native identity, expiry и parent grant. Перед транзакцией
повторно проверяется clock. Под immediate transaction обновляются
authority receipt и отдельный write grant, срок не превышает parent
grant. Неоднозначный результат будущего IPC разрешается точным
owner-only inspect, не созданием повторной записи. Metadata state
`recorded` всегда содержит `write_execution_available:false`.

Совпадение immutable receipt в хранилище — **не разрешение на выполнение**.
Следующий обязательный этап: native UI consent и private owner dispatcher,
реакция на изменения WorkspaceStore с атомарным Core revoke, live
re-attestation при действующем owner socket, общий policy/mutation gate
на каждую фактическую операцию. Если Core не может подтвердить отсутствие
отзыва или живое членство, операция не выполняется. Дальнейший write-task
endpoint требует нового подписанного домена и независимого узкого
allowlist write/edit с безопасным каноническим primary-root. Нельзя
использовать этот модуль для переключения режима на Allow, для shell,
Git, delete, child agent или обхода approval.

Source regression tests проверяют owner socket, one-time challenge,
старый parent grant, expiry, точный digest/режим, CAS, атомарное
проектное invalidation, retired lineage, индивидуальный revoke,
сохранение другого подключения. Это не live end-to-end.
