# План 184.1 — trace contract, normalization и assertions

Статус: completed (contract stage). Schema, assertions и legacy digest подтверждены; текущий статус подключения см. в 184.2.

## Scope и изменяемые контракты

Структурировать ExecutionTrace, event/run/attempt identity, terminal state, evaluator contract, assertions/results и canonical hash. Exact/subsequence, forbidden tools, canonical args, approval/effect, evidence, retry equivalence и bounds; raw content исключить до hash.

Совместимость: существующий `AttemptResult::tool_trace_digest` сохраняет
64-символьный lowercase hex формат. `ExecutionTrace::legacy_tool_trace_digest`
возвращает те же SHA-256 bytes, что `canonical_hash`, но без префикса
`sha256:`; отдельное поле, журнал или trace store не создаётся.

Важно: сохраняется только формат, а не значения. Ранее записанные
baseline-значения `tool_trace_digest` вычислялись по другому набору данных и
не сравнимы с новым digest по структуре trace. Сравнение допускается только
внутри одного baseline contract (см. «несовместимые baseline contracts не
сравниваются» в 184.0 и compatibility path в 184.3); baseline promotion
остаётся explicit Core action.

Имя `legacy_tool_trace_digest` историческое: оно зафиксировано в уже
реализованном контракте и тестах. Метод возвращает **новый** digest в
старом формате поля (без префикса), а не значение, вычисленное по
legacy-набору полей.

## Зависимости

### Блокирующие

Блокирующие: authoritative event/effect ids, redaction boundary, benchmark and fixture compatibility.

### Опциональные

Интеграции, обозначенные опциональными в overview, не блокируют базовый контракт этого этапа.

## Recovery и rollback

Partial/unknown events → Invalid/Interrupted; unknown schema/event не success. Hash только redacted canonical trace. Общий rollback/disable и правила destructive data cleanup — в 184.0.

## Verification

Unit: normalization/hash, legacy digest format (значения сознательно не сравниваются со старыми baseline-значениями — только формат), args,
order, approval binding, retry target linkage, terminal outcome consistency,
bounds, unknown fields/status, stable reason-code serialization and incompatible
versions.

## Release evidence

Общие правила и состав evidence — в 184.0; для этого этапа зафиксированы schema/contract versions, migration/compatibility result и focused test/CI evidence (см. Verification). Не выдавать плановые проверки за выполненные.

## Критерии выхода

- [x] Schema, stable reason codes и digest, совместимый по формату со старым `tool_trace_digest` (значения не сравнимы — см. выше); no second trace store.
- [x] Внутренние ссылки разрешаются и git diff --check проходит.
- [x] Canonical docs не обновлены преждевременно: поведение ещё не подтверждено (capture не подключён, см. 184.2), их обновление отложено до 184.2/184.4.
