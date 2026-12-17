# План 187.2 — Windows UIA adapter, dispatch и recovery

Статус: active implementation contract. Этап следует после overview 187.0 и предыдущих этапов этого направления.

## Scope и изменяемые контракты

Windows coordinator: exact enumeration, UIA-first, background-first actions, capability-bounded dispatch, pre-effect recheck, readback and separate postcondition verification. Helper only through Supervisor if needed.

Реализовать actual window/monitor capture через поддерживаемые Windows API, локальный OCR и grounding over bounded frames, foreground coordinate/key/text/drag/scroll input для non-UIA окон, DPI/multi-monitor mapping, focus/input lease с освобождением при stop/failure, explicit foreground grant. Использовать existing cross-modal grounding и существующие API/CLI tools; не внедряться в процессы и не обходить capture/input restrictions. Завершить signer/dispatch интеграцией 187.3 до открытия mutation. Fixture без UIA должен подтвердить capture/OCR, input и независимую проверку эффекта; protected/occluded/session loss/cancel/crash должны корректно останавливаться.

## Зависимости

### Блокирующие

Блокирующие: 187.1, supervisor/job lifecycle, supported Windows APIs and effect ledger.

### Опциональные

Интеграции, обозначенные опциональными в overview, не блокируют базовый контракт этого этапа.

## Recovery и rollback

Before-dispatch retry only with same valid observation; after possible dispatch = UnknownOutcome/no retry; helper generation invalidates tokens.

Rollback/disable сохраняет действующие policy и ранее записанные данные; destructive data cleanup требует отдельного migration contract.

## Verification

Windows fixture apps: UIA invoke/value, multi-window, unsupported/occluded, session unavailable, cancel/crash, foreground preservation.

## Release evidence

Зафиксировать schema/contract versions, focused test/CI evidence, migration/compatibility result, bounded diagnostics и подтверждение recovery/security invariants. Не выдавать плановые проверки за выполненные.

## Критерии выхода

- [ ] Background refusal never auto-escalates; foreground requires explicit delivery mode/policy/approval.
- [ ] Расширенные требования этого этапа подтверждены проверками, указанными выше; scope соответствует 187.0.
- [ ] Внутренние ссылки разрешаются и git diff --check проходит.
- [ ] Canonical docs обновляются только после подтверждённого поведения.
