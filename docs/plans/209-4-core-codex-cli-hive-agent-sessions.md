# План 209.4 — Verification, compatibility и release evidence

## Цель

Подтвердить изоляцию агентных sessions, сохранность текущих Hive API routes,
совместимость app-server и достаточность диагностики/документации.

## Проверки

- Contract/storage: legacy settings, migration/reopen, bounded metadata,
  uniqueness и retention.
- Runtime: fake app-server tests для `thread/start`, `thread/resume`,
  `turn/start`, `turn/interrupt`, notifications, authentication-unavailable,
  protocol mismatch и process lifecycle.
- Hive integration: раздельные threads при параллельной работе, role/grant
  denial, nested delegation, cancellation, stale lease, Core restart,
  unknown outcome, no duplicate side effects и no silent fallback.
- UI: отображение независимых session states, reconnect/replay, unavailable,
  failed, interrupted, recovery_required и отсутствие сырых payloads.
- Регрессия: текущий API Model Gateway, primary/fallback pool, quota, codex chat
  route и отсутствие Codex backend должны сохранить существующее поведение.

## Release и документация

- Обновить канонические `docs/architecture/hive.md`,
  `docs/architecture/model-routing.md`, `docs/providers/openai-and-codex.md`,
  `docs/current-state.md` и при необходимости `docs/agent-reference.md`.
- По `modules.manifest.json` определить все затронутые modules; для каждого
  source module bump `release-versions/<module>.txt` на `+1` от origin/main и
  обновить единственную текущую секцию соответствующего release note.
- Проверить backward-compatible Hive contract, IPC generation, manifest и
  отсутствие конфликтов release tags по правилам `AGENTS.md`.
- Подготовить release evidence с результатами CI, app-server protocol/version,
  миграцией и восстановлением. Обновить active plan до закрытия только после
  всех проверок.

## Ограничения среды

Локальные `cargo build/test/check/doc`, Electron build/test/vitest и e2e
запрещены корневым `AGENTS.md`. Разрешённые проверки до push: чтение кода,
`git diff --check`, manifest/pre-push scripts. Push и наблюдение за Actions —
только по отдельной прямой просьбе Романа; после разрешённого push требуется
дождаться всех вызванных workflows до зелёного результата.

## Проверки выхода

- [ ] Все blocking security and recovery tests проходят в CI.
- [ ] Существующие Hive API маршруты и обычный `codex_cli` чат не регрессируют.
- [ ] App-server incompatibility и auth/availability failure видны пользователю.
- [ ] Module releases, notes, manifest, docs и release evidence согласованы.
- [ ] Нет локально выполненных запрещённых compile/test команд.

## Rollback

Feature выключается через backend setting. Существующий API route и его
credentials/budgets остаются неизменными. Не удалять persisted session mapping
при downgrade: новые клиенты могут безопасно игнорировать его, а Core recovery
не повторяет неизвестные turns.

## Зависимости

Блокирующие: этапы 1–3; все CI checks и security gates; explicit push approval
перед Actions наблюдением.
