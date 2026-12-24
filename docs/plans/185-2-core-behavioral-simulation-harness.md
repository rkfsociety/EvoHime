# План 185.2 — turn runtime, persistence и recovery

Статус: active implementation contract. Этап следует после overview 185.0 и предыдущих этапов этого направления.

## Scope и изменяемые контракты

Оркестрировать bounded turns через existing Core runtime/Tool Simulation Runtime; committed turn checkpoints в существующем benchmark/evidence store.

## Зависимости

### Блокирующие

Блокирующие: 185.1, Tool Simulation Runtime, workflow/child and idempotent persistence.

### Опциональные

Интеграции, обозначенные опциональными в overview, не блокируют базовый контракт этого этапа.

## Реализованный срез: durable turn journal

Core 902 (исходники, CI ожидается) добавляет метаданные synthetic turns
в существующий benchmark store и facade evaluation. Новая аддитивная
таблица, не новый владелец задач: ключ run/attempt/position, SHA-256
замороженного snapshot, узла и входа. Резервирование атомарно до dispatch,
только для running run и незавершённой попытки. Повторный begin не даёт
разрешения dispatch; следующая позиция требует committed predecessor
с совпадающим snapshot и ожидаемым узлом. Максимум 32 позиции.
Commit неизменяем, точный повтор возвращает ExactReplay; изменённая
идентичность, evidence или закрытый run отклоняются. Хранятся только
digest типизированного перехода/trace и ожидаемого следующего узла,
не сообщения, выходы инструментов или ключи. Pending после сбоя
не считается завершением и не допускает повторного dispatch.

Таблица устанавливается при обычном startup, а при restore старого
архива того же schema version — на проверенной staging-копии, до swap.
Версия SQLite остаётся 189. Регрессии: reopen pending, duplicate commit,
изоляция snapshot и попыток, terminal/closed run, предел 32,
совместимость старого backup. Это пока storage contract, НЕ живой
runtime: scoped synthetic approval, вычисление/проверка authoritative
trace и transition, восстановление из committed checkpoint, интеграция
Core и end-to-end испытания остаются открытыми.

## Recovery и rollback

Resume только с committed turn при matching hashes; ambiguous mid-turn не повторяется; no network or real adapter.

Rollback/disable сохраняет действующие policy и ранее записанные данные; destructive data cleanup требует отдельного migration contract.

## Verification

Integration: clarification, approval, failure/retry, injection, unavailable fixture, cancellation, no-real-fallback, duplicate commit.

## Release evidence

Зафиксировать schema/contract versions, focused test/CI evidence, migration/compatibility result, bounded diagnostics и подтверждение recovery/security invariants. Не выдавать плановые проверки за выполненные.

## Критерии выхода

- [ ] Tool Simulation Runtime остаётся effect interception owner; его ephemeral cache не считается durable.
- [ ] Внутренние ссылки разрешаются и git diff --check проходит.
- [ ] Canonical docs обновляются только после подтверждённого поведения.
