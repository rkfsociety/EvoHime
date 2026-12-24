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

Core 899 сохраняет повтор только для точного bounded invocation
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
schema binding и bounded cache/output. Core 899 / Android 186 опубликованы:
[Core CI](https://github.com/rkfsociety/EvoHime/actions/runs/51474307900),
[Android CI](https://github.com/rkfsociety/EvoHime/actions/runs/51474195979),
[compatible manifest 1182](https://github.com/rkfsociety/EvoHime/releases/tag/compatibility-v0.0.1182)
подтверждены для одного SHA.

## Versioned frozen scenario contract, 2026-12-24

В existing `tool_simulation_runtime::scenario` добавлены version 1:
`ScenarioDefinition`, `ScriptedActor`, `SyntheticEnvironment`,
`ScenarioBounds` и redacted `ScenarioRunSnapshot`. Граф и actor связаны
по точным turn IDs, не более 32 turns, 8 KiB на synthetic message и
64 KiB на actor script. Владелец Core передаёт независимые model/policy
hash, capabilities, resource ceiling и seed; сценарий может только
сузить ограничения. Ссылки среды сверяются с точной зарегистрированной
fixture целиком (tool/input/fixture hashes), canonical tool ID и
существующим Plan 184 contract hash.

Frozen snapshot содержит только hashes и identity, без текста и outputs.
Typed observation выбирает единственный переход, unknown/ambiguous
остаются ошибкой, cancellation не продолжает сценарий, переходы
ограничены числом committed turns. `simulate_fixture` делегирует
существующему interceptor только frozen fixture/DryRun с matching run/policy,
отклоняя неподтверждённое расширение среды и Real/Emulated. Это не grant
approval, не выполнение модели и не самостоятельный scheduler.
Пять deterministic unit tests покрывают воспроизводимость, typed edges,
лимиты/отмену/unknown, authority, fixture binding/no real fallback,
версию и отсутствие fixture. Core 900 / Android 187 опубликованы:
[Core CI](https://github.com/rkfsociety/EvoHime/actions/runs/51479165666),
[Android CI](https://github.com/rkfsociety/EvoHime/actions/runs/51479047186),
[compatible manifest 1183](https://github.com/rkfsociety/EvoHime/releases/tag/compatibility-v0.0.1183)
подтверждены для одного SHA.

Stage 185.2 всё ещё требует authoritative Core turn owner, фактического
связывания synthetic approval с exact run/turn/tool/input, committed-turn
persistence/recovery, cancellation и интеграционных испытаний. Snapshot
match не является разрешением на повтор mid-turn. Этап 185 не закрыт;
trace aggregation/CLI через Benchmark Matrix также остаются открытыми.

## Verification

Unit: schema/hash, deterministic transitions, limits, capability widening, approval isolation, unknown transition.

## Release evidence

Зафиксировать schema/contract versions, focused test/CI evidence, migration/compatibility result, bounded diagnostics и подтверждение recovery/security invariants. Не выдавать плановые проверки за выполненные.

## Критерии выхода

- [ ] Scripted mode reproducible; actor/text не authority.
- [ ] Внутренние ссылки разрешаются и git diff --check проходит.
- [ ] Canonical docs обновляются только после подтверждённого поведения.
