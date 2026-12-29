# 220.2 — Приоритетный выбор, запуск, инструкции и recovery

Статус: В исходниках: реальный выбор Королевой, приоритет инструкций проекта, строгая привязка модели и бюджета, блокировка неизвестного исхода. Восстановление неизвестного назначения требует подтверждения остановки; до этого повторный запуск запрещён. CI и живое исполнение ожидаются.

Blocking: [220.1](./220-1-hive-project-specialists.md), реальные существующие Hive delegation/lease/lifecycle, backend selection 209/214. Optional: durable task graph 216 в части фактического recovery, не новый scheduler.

## Выбор специалиста

5. Matching and actual runtime: crates/tool-runtime/src/tools/agent.rs:91–145 and associated schema (role,prompt,agent_name,scope etc) add optional stable specialist_id and expected revision; typed role matching from bounded enum/tags defined by owner, not fuzzy keyword routing alone. Queen system prompt catalog: exact project only, suitable role/type, purpose, name/id/revision/priority and available state, no full instructions necessary. Deterministic Core resolver first selects exact eligible active manual matching requested role, descending priority then stable ID tie-break, before builtins/custom; explicit same-project manual ID must match role and current revision or conflict; cannot pass dynamic alias to bypass specialist. Only when no matching active configured specialist exists is existing dynamic role fallback permitted. If matching manual exists but busy, unavailable model/permissions, broken record/storage, return typed busy/unavailable/blocked; schedule next wave, no dynamic duplicate or silent paid fallback. Paused/retired are explicit owner exclusion. Existing dynamic hive_register_role remains separate, cannot overwrite manual ID/profile; don't introduce templates. If several same-type specialists capable, choose next available in priority order, no double reservation of same stable agent. Keep max per project/global/backend and project pause (hive_delegation.rs:1500–1571,1749–1757,1843–1867), implementer scope restriction :1771–1810, no permission widening.

6. All routes common: core_agent_execution.rs:6619 automatic recovery, :9051 reserved batch, :10281 sequential plus :10289 register; Codex eva_delegate_batch and ordinary Hive delegation both use same exact resolver/pin. Select and reserve atomically before accepting batch; pin agent/profile revisions+hash, name, model/effort/backend/route ref+config revision, project binding and permission intersection; stable assignment/session identity includes agent ID. Event :1610–1647 record actual selected specialist_id, revisions/hash, typed reason priority/explicit/no-match, assignment and model route, safe user-visible badge. Persist snapshot with existing assignments; continuation reuses exact pin or explicit stale/unavailable if no safe resolution, never selects newly edited profile mid-run.

### Таблица решения

| Состояние | Результат |
| --- | --- |
| Есть несколько доступных активных подходящих | Приоритет по убыванию, стабильная развязка равенства, атомарное назначение |
| Есть выбранный явный ID этого проекта и совместимой роли | Назначение exact ID и проверенной ревизии |
| Подходящий есть, но занят | Следующий совместимый доступный либо ожидание; не дублировать активное назначение |
| Подходящий есть, но model/route/permission/revision недоступны | Типизированное blocked/stale/waiting; без тайного fallback |
| Подходящего активного нет | Существующий dynamic путь с прежними ограничениями |
| Нельзя достоверно прочитать каталог или доказать project identity | Явная ошибка; не превращать unknown в no-match |

## Передача инструкции и модели

7. Actual prompt and permissions: execution context typed pinned specialist, system-level subordinate segment with bounded escaped individual instructions, loaded from exact immutable profile; AGENTS/project constraints higher priority, individual cannot override tool permissions, task scope, commit/push policy, provider restrictions or project safety. Preserve Queen-only owner instructions; pass relevant common project constraints through existing trusted handoff, not dump Queen text where scope forbids. Do not concatenate into child user task or parse user-injected [Hive Task] delimiters (:4627–4639). Intersect existing parent/project/tool grants + profile tools as restriction, no new permission. Mandatory instruction segment must survive context compaction/continuation; after assembling actual request_messages and immediately before dispatch assert canonical segment/hash present or typed budget error, no lossy silent trimming. Log only hash/rev/bytes, no instructions or keys. Test actual outgoing messages with mocked provider (including compaction and Codex session actual prompt), not just CSS/catalog or preassembly hash.

8. Per-agent model: restrict MVP to same explicitly active backend; use configured trusted model/catalog/effort/route ref only, no arbitrary endpoint/credentials. Pin exact manual model selection throughout specialist run including retries; API gateway per-step refresh currently expected for dynamic workers, so isolate specialist pin and do not alter global behavior. Provider availability/revocation rechecked without switching; if route/model not accessible or rate limited, block/wait; automatic alternate/paid fallback forbidden even via strategy layer. For Codex use trusted child model+effort selection independent from Queen pin but same permitted backend; exact invalid model/effort => blocked, not default. Explicit model chosen by owner is not itself a guarantee of free billing; only verified configured route, no silent fallback. Existing dynamic fallback unchanged except no-match condition; don't enable autonomy at startup.

При изменении active default для следующей задачи не подменять уже закреплённый специалистом model/effort. Если владелец явно выбрал наследование — разрешить выбранное значение один раз при admission; изменения каталога/доступа перепроверять. Одного красивого имени модели в UI или request alias недостаточно: actual dispatched route/model и assignment должны быть подтверждены. Не включать дополнительный reviewer/ложную эскалацию paid route; fallback должен оставаться в допустимых рамках.

## Recovery и rollback

Использовать существующий assignment/session fencing и durable lifecycle. Запись назначения до model dispatch должна исключать duplicate при restart/повторной операции; если durable claim не подтверждён, не запускать один и тот же эффект автоматически. Pinned профиль и instructions защищаются от потери во время compaction и continuation. Если правильная инструкция не помещается, typed budget error или безопасное уменьшение вспомогательного контекста; нельзя выкинуть инструкцию незаметно. Отзыв project permission не превращается в право из старого pin. Feature gate при откате выключает новые ручные назначения, сохраняет историю, не подменяет ошибку dynamic агентом.

## Verification и release evidence

B. Resolver: two same-type active A priority 90/B priority 10 => A; same priority tie stable ID; role absent => dynamic; exact explicit ID same-project matches; wrong project/type/stale rev => blocked; busy high priority chooses next valid available match, no dynamic if all busy/unavailable; paused/retired excluded; storage error cannot become 'none'; normal tools cannot register a colliding alias; sequential, homogeneous batch, Codex batch, automatic research all share resolver; reservation/capacity enforce one active assignment per specialist, existing max agents limits retained.

C. Actual model tests: fake transport records received request, asserts unique synthetic marker from project rules and distinct specialist instructions, priority winner name/ID/role/profile ref and exact model/effort; omitted instruction under context pressure must fail typed; both model API and Codex prompt capture. Profile/model edit while in-flight preserves old pin across steps and continuation; next run new revision. Restrictive parent or project permission denies specialist write even if instructions ask for it; revocation blocks subsequent write; route unavailable/rate-limited does not dispatch alternative paid provider. No enable on process startup/create/edit/activation.

- [ ] Sequential, batch, Codex direct и recovery вызывают один проверенный resolver; нет обходного пути
- [ ] Блокировка/пауза/отзыв/повтор не создают дубликаты и не расширяют права
- [ ] Fake transport видит точную индивидуальную instruction плюс project rule, сохраняются при сжатии; фактическая модель и route привязаны к assignment
- [ ] CI и точные SHA; проверены false-positive-guards, не только названия/строки.
