# План 184.3 — evohime-eval, Benchmark Matrix и CI diagnostics

Статус: planned, blocked by 184.2 — этап следует после [overview 184.0](./184-0-core-execution-trace-evaluation.md) и [этапа 184.2](./184-2-core-execution-trace-evaluation.md); реализация не начинается, пока критерии выхода 184.2 не выполнены.

## Scope и изменяемые контракты

Расширить fixture schema и evohime-eval (каталог gates и режимы — [docs/evaluations.md](../evaluations.md)): static/deterministic/explicit real; добавить report refs/counts/hard failure в BenchmarkAttempt; bounded CI reason codes; compatibility path для старых fixtures и baseline-ов с учётом несравнимости старых digest-значений (см. 184.0/184.1).

## Зависимости

### Блокирующие

Блокирующие: [этап 184.2](./184-2-core-execution-trace-evaluation.md), current fixture loader and benchmark aggregation.

### Опциональные

Интеграции, обозначенные опциональными в [overview 184.0](./184-0-core-execution-trace-evaluation.md), не блокируют базовый контракт этого этапа.

## Recovery и rollback

Schema mismatch/unavailable остаётся typed; real не заменяется другими modes. Общий rollback/disable и правила destructive data cleanup — в 184.0.

## Verification

Внутренние ссылки этого плана разрешаются фактическим существованием целевого пути в checkout; машинная проверка — `pwsh -NoProfile -File .\scripts\documentation.tests.ps1` (gate резолвит относительные markdown-ссылки tracked-файлов и падает на отсутствующем пути) вместе с `git diff --check`. При недоступности shell каждый целевой путь подтверждается листингом, а расхождения — чтением итогового diff.

CLI/CI matrix проверяет mode isolation, per-assertion output, baseline compatibility and redaction.

## Release evidence

Зафиксировать schema/contract versions, focused test/CI evidence, migration/compatibility result, bounded diagnostics и подтверждение recovery/security invariants. Не выдавать плановые проверки за выполненные.

## Критерии выхода

- [ ] Old fixtures получают явную compatibility path/error; digest сохраняет provenance.
- [ ] Ссылки плана на [184.0](./184-0-core-execution-trace-evaluation.md), [184.2](./184-2-core-execution-trace-evaluation.md), [184.4](./184-4-core-execution-trace-evaluation.md) и [evaluations](../evaluations.md) разрешаются листингом целевых путей и проверкой `scripts/documentation.tests.ps1`; `git diff --check` проходит.
- [ ] Canonical docs обновляются только после подтверждённого поведения.
