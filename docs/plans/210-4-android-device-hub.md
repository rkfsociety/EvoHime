# План 210.4 — Acceptance, CI и закрытие

Blocking: 210.1–3, 184/185 trace/behavior evidence; 187 для GUI. Optional: дополнительные vendor adapters.
- CI: Rust schema/policy/transport fixtures, Android bridge/permission/lifecycle tests, security regressions, package build. Локально не собирать и не тестировать согласно AGENTS.md.
- Реальные устройства: Android без root + Windows companion по LAN (pair, observe, разрешённое действие, verify, revoke); Linux SSH (host key mismatch, read-only и scoped mutation); USB OTG serial fixture (attach, permission, detach); BLE/ADB/MQTT/принтер — отдельные gates на поддерживаемом оборудовании.
- Negative cases: чужое устройство, spoofed discovery, expired grant, replay, malformed payload, TLS mismatch, network switch, process death, duplicate dispatch, concurrent agents, stop, физический interlock. Проверить отсутствие credentials и чувствительных payloads в logs/model context.
- Windows GUI: только после acceptance 187; exact target, observation, approval, effect readback. Улей: проверенный delegated grant, cross-agent denial, revoke.
- [ ] MVP LAN/SSH/USB доказан на реальном оборудовании; недоступные адаптеры явно маркированы.
- [ ] UI, chat, voice используют общий контракт; no automatic model switch.
- [ ] Recovery и rollback проверены; unknown outcome не выдаётся за успех.
- [ ] Все заявленные transports имеют evidence либо явно отложены отдельным согласованным планом.
- [ ] Обновлены architecture domain, current-state, release-evidence, roadmap, development-plan и каталог; временные файлы удаляются только после закрытия.
## Rollback / release evidence
Per-adapter disable, revoke, migration compatibility; сохранять commit/package version, OS/API level, hardware class, fixture ID, policy hash, verifier/outcome, CI links. Не публиковать секреты или private addresses. Версии модулей повышать только при изменении исходников по AGENTS.md.

## Общие ограничения
Core/portable runtime владеет политикой, состоянием и результатом; Android Java/JNI — адаптер ОС, UI — проекция. Не создавать второй ToolRegistry, scheduler, approval engine или model gateway. Использовать существующие контракты по мере доступности на Android; отсутствующий portable gate означает unavailable, не обход. Только собственные или явно авторизованные устройства. Не требовать root, не обходить системные разрешения. Модель и провайдер не переключаются автоматически.
