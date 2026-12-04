# План 208.4 — Verification, release evidence и closure

## Scope

1. Провести полный review diff: scope Chat/Hive, четыре окна, приоритет Manual,
   persistent learned estimates, process-local pending waits, safe redacted
   diagnostics, migration/backup и cancel/shutdown.
2. Обновить канонические документы после реализации:
   `docs/architecture/model-routing.md`, `docs/architecture/hive.md`,
   `docs/providers/README.md`, `docs/current-state.md` и
   `docs/development-plan.md`. Перенести в архитектуру только подтверждённый
   контракт; удалить временные plan-файлы после закрытия направления.
3. Записать в `docs/release-evidence.md` schema/migration version, scope key,
   формулы derived windows, feedback classification, recovery semantics,
   redaction checks и фактические focused CI links.

## Зависимости

### Блокирующие

- Планы 208.1–208.3; CI jobs для local storage, model gateway, Core, IPC и
  Electron; проверенный Windows acceptance path.

### Опциональные

- Provider-specific integration evidence, если для конкретного профиля
  существуют безопасные mocked headers/429 fixtures. Платные API probes не
  нужны и не запускаются.

## Verification gates

- Storage/migration, Core scope-routing и provider-window unit tests.
- Интеграционные проверки последовательной и параллельной отправки, 429 wait,
  cancellation, restart загрузки estimates и отсутствия restart resume для
  pending wait.
- IPC compatibility/typecheck, UI tests для Auto/Manual и старых профилей.
- `pre-push-check.ps1`, `git diff --check` и все затронутые CI workflows; на
  рабочей машине не запускать локальные сборки или тесты согласно `AGENTS.md`.
- До push не делать внешних изменений; push выполняется только по прямой
  просьбе пользователя с соблюдением CI-протокола проекта.

## Rollback

- Feature flag/режим Auto отключается, прежние ручные caps остаются доступными.
  Learned rows остаются инертными и могут быть очищены позднее отдельной
  миграцией; пользовательские provider profiles не переписываются.
- Откат отдельных UI/IPC изменений не должен менять сохранённые manual values.

## Критерии закрытия

- [ ] Четыре окна калибруются и используются по подтверждённому контракту.
- [ ] Chat и Hive изолированы; каждый scope разделяет cap между своими
      параллельными задачами.
- [ ] Локальные caps и request-rate 429 откладывают, а затем продолжают запрос
      без terminal error только от исчерпания окна.
- [ ] Learned estimates persistent; pending wait Core-lifetime only.
- [ ] CI зелёный, release evidence сохранено, канонические документы
      актуализированы; plan 208 удалён из активного каталога.
