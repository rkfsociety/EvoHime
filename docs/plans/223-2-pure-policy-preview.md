# 223.2 — Общий evaluator без эффектов

Статус: запланировано.

Исследовать текущую композицию decide/match_request в standing_approval_profiles.rs, approval_policy_profiles.rs, execution_policy_profiles.rs и policy_gate.rs. Выделить общий чистый контур расчёта на считываемом snapshot, не вводить вторую политику. Правила deny/confirmation/allow и приоритет проекта сохраняются; nested/chained/quoted shell формы обрабатываются существующим поддерживаемым parser. Неподдерживаемые формы не разрешать по угадыванию.

Фактический запуск использует исходный preflight и recheck_before_effect с текущим policy snapshot; смена args, scope, revision, owner, grant или expiry инвалидирует старый вывод. Preview никогда не consume standing approval или claim; доступ к нему не расширяет effect capabilities.

Приёмка: fixtures одинакового состояния дают совпадающее решение с фактическим policy gate, кроме явного unknown при непредставимом контексте. Mutation spies подтверждают ноль writes, execution, network/model invokes, approval consumption. Mixed versions и stale/revoked snapshot не приводят к allowed эффекта.
