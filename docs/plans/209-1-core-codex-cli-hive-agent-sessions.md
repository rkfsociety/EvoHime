# План 209.1 — Settings, contracts и durable session identity

## Цель

Закрепить backward-compatible настройки backend и минимальный durable контракт
одной Codex thread на одно Hive agent assignment до запуска процессов.

## Изменения

- Добавить typed enum backend (`model_gateway` по умолчанию, `codex_cli` только
  по явному выбору). Сохранить существующие `hive_provider_profile`, fallback,
  model limits и reset semantics; Codex не притворяется provider profile.
- Добавить bounded `HiveAgentSessionProjection`: assignment/task ID, role,
  backend, модель, opaque thread ID для Core, typed lifecycle state, timestamps,
  безопасный reason code и bounded activity counters. В публичный snapshot
  отдавать только необходимое для UI.
- Выбрать существующий durable owner для связи `child_task_id → thread_id`.
  Предпочесть расширение Core child checkpoint/event owner; новая таблица в
  `evohime-local-storage` нужна только если checkpoint не может атомарно
  сохранять metadata и recovery state.
- Обеспечить uniqueness для активного `(child_task_id, backend)` и запрет
  привязать один thread к двум независимым assignment IDs.
- Не хранить prompts, transcripts, environment, credentials или полный raw
  app-server payload. Задать bounded retention для terminal metadata.
- Согласовать versioned serde/JSON schema и additive Hive snapshot fields;
  старые snapshots/settings без нового поля читаются как `model_gateway`.

## Файлы и владельцы

- `crates/evohime-hive-contract/src/settings.rs` — настройка и default.
- `crates/evohime-hive-contract/src/state.rs` — agent session projection.
- `crates/evohime-core/src/child_workflow.rs`, `child_executor.rs` и/или
  `core_journal_children.rs` — привязка к task lifecycle.
- `crates/evohime-local-storage/src/` — только при доказанной необходимости
  durable migration/store.
- `docs/architecture/hive.md` — после реализации канонический контракт.

## Проверки

- Старый HiveSettings JSON остаётся читаемым и выбирает прежний API backend.
- Несовместимая/слишком большая session metadata отклоняется безопасно.
- Повторное сохранение одного task/session идемпотентно; один thread нельзя
  связать с разными assignments.
- Если вводится schema migration, migration/reopen/backup recovery проверяются
  в CI на старой и новой базе.

## Recovery и rollback

До первого Codex turn отсутствие записи не требует recovery и допускает новый
thread. После фиксации thread ID Core обязан сохранять стабильную связь при
restart. Неизвестный outcome не откатывает metadata и не создаёт второй thread
автоматически. Откат функции — отключение настройки; persisted rows остаются
readable и не изменяют API route.

## Gate этапа

- [ ] Backend и session identity имеют backwards-compatible typed contracts.
- [ ] Session linkage атомарна, уникальна и не содержит transcript/secrets.
- [ ] Выбрано и документировано единственное место durable storage.

## Зависимости

Блокирует этапы 2–3. Разрешено переиспользовать существующие schema, event и
checkpoint owners; новый runtime/storage механизм не вводить без evidence.
