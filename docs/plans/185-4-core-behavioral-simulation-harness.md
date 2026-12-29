# План 185.4 — determinism/security/recovery evidence и closure

Статус: active implementation contract. Этап следует после overview 185.0 и предыдущих этапов этого направления.

## Scope и изменяемые контракты

Подготовить clarification/wrong-action/approval-denial/retry/injection/recovery scenarios; обновить eval schema и canonical docs.

## Зависимости

### Блокирующие

Блокирующие: 185.1–185.3 и plan 184 evidence.

### Опциональные

Интеграции, обозначенные опциональными в overview, не блокируют базовый контракт этого этапа.

## Recovery и rollback

Проверить restart at committed boundary, mid-turn, stale revision/environment, parallel CI isolation.

Rollback/disable сохраняет действующие policy и ранее записанные данные; destructive data cleanup требует отдельного migration contract.

## Verification

Focused unit/integration/recovery/security/Windows and CI artifact checks.

В CI требуется подтвердить проверки Core для очереди, смешанных маршрутов,
подмены шлюза, запрета доступа к файлам и сети, повторных вызовов, лимитов,
отмены и решений владельца. Тест [scenario_restart](../../crates/evohime-eval/tests/scenario_restart.rs)
запускает отдельные процессы и сверяет итог с непрерывным запуском.
Проверить также две попытки в eval-gate и отказ при неоднозначном шаге.
29.12.2026: в [evaluation gate](https://github.com/rkfsociety/EvoHime/actions/runs/52610639506) для коммита `ee89ba5a245095fd0d58305a57053dc9f5526e9e` прошли 8 тестов CLI и отдельный `scenario_restart` (1/1); детерминированный сценарий с двумя попытками также зелёный. [Core CI](https://github.com/rkfsociety/EvoHime/actions/runs/52610773980) и [совместимый выпуск 1383](https://github.com/rkfsociety/EvoHime/releases/tag/compatibility-v0.0.1383) подтверждены. Полный рабочий цикл с реальными разрешениями, адаптерами и провайдером этим не доказан.

## Release evidence

Зафиксировать schema/contract versions, focused test/CI evidence, migration/compatibility result, bounded diagnostics и подтверждение recovery/security invariants. Не выдавать плановые проверки за выполненные.

## Критерии выхода

- [ ] Scripted local-first acceptance выполнен; model-driven actor не требуется для MVP.
- [ ] Внутренние ссылки разрешаются и git diff --check проходит.
- [ ] Canonical docs обновляются только после подтверждённого поведения.
