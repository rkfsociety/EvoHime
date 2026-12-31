# 222.2 — Исполнение и восстановление

Статус: запланировано.

Использовать текущий daemon observation/scheduling/outbox, Core dispatch/admission и hive_delegation.rs. Сделать дозированное ожидание по причине: project failure, isolation, survey, shared provider cap. Backoff проекта A не останавливает B; реальный общий cap ограничивает обоих. Сброс только при проверенном изменении соответствующего состояния, user retry либо истечении известного срока, без busy loop.

При перезапуске сверить durable reservation, receipt и владение; неопределённый эффект не посылать повторно до reconciliation. Не повторять irreversible действие из-за timeout. Простой наблюдатель уровня 1 не вызывает модель, не делает платный probe; работа уровня 2 только при новом полезном сигнале и доступном бюджете 208. Safe stop-after-current прекращает новые назначения, доводит текущие до подтверждения/безопасного checkpoint.

Приёмка: fault injection до/после reservation, dispatch, receipt, acknowledgement, restart; повтор не создаёт вторую задачу. Проект B продвигается при локальной ошибке A; модельные вызовы уровня 1 равны нулю; пауза сохраняется при рестарте.
