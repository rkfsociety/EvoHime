# Evaluation catalog и smoke gates

Локальный deterministic gate запускается из корня репозитория:

```powershell
.\scripts\eval-gate.tests.ps1
.\scripts\security-eval-gate.tests.ps1
cargo eval --fixture tests/evals/fixtures --case tool-use-001 --mode deterministic --verbose
```

Каталог `tests/evals/` содержит синтетические versioned fixtures, JSON Schema и
пороговые значения. Runner проверяет bounded limits, обязательные поля,
запрещённые secret/PII markers, запускает существующие Core deterministic evals
и печатает JSONL verdict с fingerprint и redacted trace. `fail`, `blocked`,
`no_verdict`, `flaky` и неразрешённый `skipped` не являются pass.

Fixture schema 2.0 требует observed_trace и versioned trace_contract.
Runner вычисляет verdict по нормализованным событиям, а не по строкам
ожидаемых действий. Отчёт содержит trace/contract hashes и bounded assertion
reason codes; raw events, prompt и tool args не выводятся. Fixture schema 1.0
не даёт pass: runner возвращает legacy_fixture_missing_trace_contract.

Static оценивает frozen cassette, deterministic дополнительно запускает
Core deterministic evals и подходит для PR/Gate B. Real доступен через
benchmark-команду и требует явные параметры --model-port и --model; он
использует Core local-model executor и не подменяется synthetic mode. Для
запуска нужен suite с одним model profile и поддержанными real challenge
limits. Если challenge требует trace capture, а runtime не предоставил trace,
попытка получает unavailable и не может пройти.
Static/deterministic suite связывает отдельную source attempt с точной парой
model/agent profile и номером попытки; пропущенный или повторно назначенный
source trace не даёт pass.
Параметр --model указывает alias локальной модели, выданный Core runtime
(формат evohime-adaptation- плюс 16 строчных шестнадцатеричных символов).
В real suite единственный model profile должен иметь provider local и поле
model, точно совпадающее с переданным alias; так отчёт остаётся привязан к
исполненному профилю.

```powershell
cargo eval --fixture tests/evals/fixtures --mode static
cargo eval benchmark --suite tests/evals/benchmarks/core.json --mode deterministic --attempts 3
cargo eval benchmark --suite <real-suite.json> --mode real --model-port <port> --model <local-alias>
```

Smoke packaged runtime остаётся отдельным Gate C и не заменяет evaluation или
Gate S.

Каждый новый feature/regression fixture должен содержать happy-path и
failure/edge-path, уникальный `id`/`fixture_version`, synthetic data и одну
локальную команду воспроизведения. Артефакт CI сохраняется как redacted JSONL в
`artifacts/eval-gate/summary.jsonl`.

Workflow `.github/workflows/eval-gate.yml` запускает CLI tests, fixture gates
и benchmark attempt evidence при изменении этих контрактов и фикстур.
