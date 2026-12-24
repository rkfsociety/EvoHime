# План 185.1 — scenario/actor/environment/run contracts

Статус: active implementation contract. Этап следует после overview 185.0 и предыдущих этапов этого направления.

## Scope и изменяемые контракты

Задать versioned Scenario, scripted/canned actor, typed observation predicates, synthetic environment refs, turn/resource policy, outcome contract и frozen run snapshot.

## Зависимости

### Блокирующие

Блокирующие: tool fixture/emulation, agent/policy snapshot и план 184 TraceEvaluationContractRef.

### Опциональные

Интеграции, обозначенные опциональными в overview, не блокируют базовый контракт этого этапа.

## Recovery и rollback

Run identity фиксирует scenario/actor/environment/model/policy/seed; synthetic approval ограничен run.

Rollback/disable сохраняет действующие policy и ранее записанные данные; destructive data cleanup требует отдельного migration contract.

## Подготовка существующего Tool Simulation Runtime, 2026-12-24

До реализации multi-turn контракта выявлено нарушение существующего
idempotency boundary: повтор по одному ключу мог возвращать результат
другого run, изменённого вызова или даже `Real` после fixture-вызова.
Опциональный digest схемы fixture не был проверен, emulated output и
completed cache не имели одинаковых ресурсных границ.

Core 899 (исходники) сохраняет повтор только для точного bounded invocation
внутри `(run_id, idempotency_key)`, включая policy, mode, input, correlation
и вычисленный digest валидированной схемы ответа. Конфликт возвращает
`duplicate`; Real отвергается до cache lookup. Fixture с заданной схемой
требует соответствующего контракта, а конфликтующая замена exact fixture
отклоняется. Emulated output ограничен 64 KiB, completed cache — 256
записей без автоматического вытеснения доказательств; точный повтор
разрешён и при заполненном кеше. Сохраняется process-local owner и
запрет real fallback; дополнительных разрешений, инструментов, сетевых
вызовов или новых persistence owners нет.

Три детерминированных регрессии проверяют cross-run/replay/Real,
schema binding и bounded cache/output. CI и релизы Core 899 / Android 186
ожидаются. Versioned scenario/actor/environment snapshot, typed transitions
и durable committed-turn recovery ещё не реализованы; этап не закрыт.

## Verification

Unit: schema/hash, deterministic transitions, limits, capability widening, approval isolation, unknown transition.

## Release evidence

Зафиксировать schema/contract versions, focused test/CI evidence, migration/compatibility result, bounded diagnostics и подтверждение recovery/security invariants. Не выдавать плановые проверки за выполненные.

## Критерии выхода

- [ ] Scripted mode reproducible; actor/text не authority.
- [ ] Внутренние ссылки разрешаются и git diff --check проходит.
- [ ] Canonical docs обновляются только после подтверждённого поведения.
