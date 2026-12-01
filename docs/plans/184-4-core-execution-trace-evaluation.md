# План 184.4 — regressions, release evidence и closure

Статус: planned, blocked by 184.1–184.3 — этап следует после overview 184.0 и выполнения критериев выхода предыдущих этапов.

## Scope и изменяемые контракты

Закрыть compatibility, errors, hash/evidence mapping; обновить architecture/current-state/eval schema/release evidence только после реализации.

## Зависимости

### Блокирующие

Блокирующие: 184.1–184.3 и focused test/CI evidence.

### Опциональные

Интеграции, обозначенные опциональными в overview, не блокируют базовый контракт этого этапа.

## Recovery и rollback

Проверить crash до/после freeze, report commit и aggregation; rollback оставляет digest-only path. Общий rollback/disable и правила destructive data cleanup — в 184.0.

## Verification

Unit/integration/recovery/Windows regression по исходной постановке (issue #160, удалён после публикации плана — разрешимой ссылки нет), CI artifact inspection и ссылки.

## Release evidence

Общие правила и состав evidence — в 184.0; на closure дополнительно фиксируются trace/report hashes, source run/attempt refs и итоговый CI result. Не выдавать плановые проверки за выполненные.

## Критерии выхода

- [ ] Acceptance подтверждён evidence; baseline promotion остаётся explicit Core action.
- [ ] Внутренние ссылки разрешаются и git diff --check проходит.
- [ ] Canonical docs обновляются только после подтверждённого поведения.
