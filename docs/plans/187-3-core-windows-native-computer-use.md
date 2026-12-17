# План 187.3 — ToolRegistry/policy/approval/IPC projections

Статус: active implementation contract. Этап следует после overview 187.0 и предыдущих этапов этого направления.

## Scope и изменяемые контракты

Route through ToolRegistry/capability, PolicyGate, exact-scope approval, ReceiptRuntime and EventJournal; expose only bounded status/reason/approval over authenticated IPC.

Завершить Core signer, tool registration и authenticated service dispatch. Подключить ordinary chat task loop: observe → backend selection → execute → verify → continue (voice/Hive/workflow через существующих owners). Task-scoped grants, отдельное external disclosure, scope expansion/irreversible effect gates, cancellation/stop и bounded progress IPC. Reuse gateway/provider routing и existing tools; structured OCR/deltas для text-only/free routes, image/tool capability checks, rate limits и запрет silent paid fallback. Сохранять проверенные versioned recipes/skills через существующих owners; generated scripts только через existing sandboxed execution, без dynamic plugin loading. Проверить cross-app task, free route/cooldown, unavailable vision, redaction/consent и stop.

## Зависимости

### Блокирующие

Блокирующие: 187.2, manifests, approval/receipt and authenticated IPC; plans 184/185 provide trace/scenario fixtures.

### Опциональные

Интеграции, обозначенные опциональными в overview, не блокируют базовый контракт этого этапа.

## Recovery и rollback

Approval binds target, observation, action, policy and adapter hashes; payload drift invalidates it. Cancellation records possible effect.

Rollback/disable сохраняет действующие policy и ранее записанные данные; destructive data cleanup требует отдельного migration contract.

## Verification

Checks: no effect before approval, stale approval refusal, denial/no effect, dedup, no raw screenshot/text in IPC/trace.

## Release evidence

Зафиксировать schema/contract versions, focused test/CI evidence, migration/compatibility result, bounded diagnostics и подтверждение recovery/security invariants. Не выдавать плановые проверки за выполненные.

## Критерии выхода

- [ ] Renderer presents projection only; grounding candidate cannot mint target/pixel authority.
- [ ] Расширенные требования этого этапа подтверждены проверками, указанными выше; scope соответствует 187.0.
- [ ] Внутренние ссылки разрешаются и git diff --check проходит.
- [ ] Canonical docs обновляются только после подтверждённого поведения.
