# 223.1 — Контракт результата

Статус: запланировано.

Ограниченный типизированный request: action/tool, canonicalized args, project/workspace, текущие capabilities и rules revision/snapshot. Не принимать произвольную команду лишь для распознавания префикса; использовать существующий parser и scoped normalization, без эффекта.

Результаты: allowed, confirmation_required, denied, unavailable, unknown. Краткая причина, authority/source, scope, revision/fingerprint и expiry только если известна. allowed — вывод текущего evaluator, не effect authorization; при неизвестной возможности sandbox или неполном контексте — unknown/unavailable, не allowed.

Приёмка: аргументы и другой scope дают различный binding; недопустимые или слишком длинные inputs возвращают typed error; секреты не попадают в ответ/логи; нет durable approvals, receipt, изменения use count или записи в queue.
