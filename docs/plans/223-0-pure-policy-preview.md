# 223 — Проверяемый предварительный просмотр разрешений

Статус: запланировано, не реализовано. Создано: 2026-12-31.

## Цель
До запуска действия Ева может объяснить, что текущие правила позволят, потребуют подтверждение или запретят. Пользователь видит краткий результат, а внешний агент заранее планирует работу без лишних попыток. Preview не разрешает действие, не тратит право, не создаёт эффект, не заменяет фактическую проверку.

## Исходное состояние
В policy_gate.rs preflight получает уже рассчитанный PolicyOutcome и проверяет binding; recheck_before_effect сравнивает его. Существуют match_request/decide в standing_approval_profiles.rs/approval_policy_profiles.rs, execution_policy_profiles.rs, ipc_bridge_advanced_policy.rs, typed policy receipts/capabilities и панели профилей. docs/architecture/policy-receipts.md описывает контракт. Перед реализацией подтвердить, где проходит композиция текущих правил; не создавать отдельный параллельный evaluator.

## Границы
Не создавать новые разрешения, автоматические approval, bypass safety или отдельный policy store. Preview не выполняет модель, сеть, shell, файловые записи, claim/consume и не меняет profile; readback только в разрешённой области. Фактический execution повторно проверяет правила, аргументы, owner и актуальный snapshot. Внешний доступ опционально через принятый 221, не блокирует preview. Использовать текущие политики/receipts и совместимые части 209, 217, 220.

## Этапы
- [1. Контракт](223-1-pure-policy-preview.md)
- [2. Общий evaluator](223-2-pure-policy-preview.md)
- [3. UI и внешний readback](223-3-pure-policy-preview.md)
- [4. Приёмка](223-4-pure-policy-preview.md)
