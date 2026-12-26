# 217.3. Понятный статус общего проекта без технических экранов

Blocking: [217.2](217-2-hive-isolated-implementation-integration.md), real runtime receipts и
[216](216-0-hive-durable-task-graph.md) — typed DAG-ready projection. Optional: 213 — единый UI;
214 — отображение моделей уже существующего session projection.

## IPC и интерфейс

Переиспользовать Core-owned durable task/agent events, existing
authenticated commands + HiveStateSnapshot/OperationsPanel/active
agent details; daemon передаёт ограниченную проекцию, не выполняет
свои Git lock/release операции. Аддитивные поля из точной scope/assignment
revision: фаза исследования/работы/интеграции/проверки/публикации;
кол-во ready/running writers, blockers, dependencies, project max/
adapter cap separately, draft count/changed-file count, конфликт,
verified commit/CI outcomes; unknown показан явно. Не считать
модельное поручение активной записью, логи не заменяют receipt.

В одной существующей карточке проекта — основная настройка «Разрешить
независимую работу исполнителей» только если runtime поддержан и
policy/grants это разрешают; безопасное значение по умолчанию off,
явное подтверждение/отдельный commit/push допуск. Не добавлять
дублирующую настройку лимита, очереди, provider или пользователя.
Сохранение считается завершённым после durable ACK/correlated snapshot,
не enqueue. В рантайме показывать «Готовы 2 / изменяют 2 /
ожидают зависимостей 1» лишь при реальных статусах. «Объединение»,
«Проверка», «Опубликован код», «Проверки идут», «Версия готова» —
разные подтверждённые фазы. Переключение проекта/Stop не скрывает
оставшийся черновик или blocker.

Внутри existing run detail — последовательность связанных actual
assignments, pending dependency, bounded список изменённых
repository-relative paths при наличии пользовательского допуска к
scope, reviewer verdict, соответствующие CI/run/release ссылки и
точный SHA, не отдельные технические вкладки. Не раскрывать
absolute paths, hidden prompts, raw tool arguments, secret values,
credentials, чужой project transcript или содержимое patches по
умолчанию. Исключить raw exception/model text из HTML, использовать
typed error codes + локализованные RU/EN строки. Участники/модели
не наделяют UI новыми правами.

Conflict/known uncertain effect: понятная причина и доступные
действия (посмотреть черновик, обновить сведения, запросить
разрешённую новую интеграцию, оставить черновик). Никакой кнопки
«форсировать». Existing Stop прекращает активное выполнение по
реальной semantics; drain не означает немедленное освобождение
файлов. Пока нет durable confirmation, UI «Остановка / требуется
проверка», не «Готово». Old Core/snapshot без support — скрыть
unsupported mutable control и показать legacy capability honestly;
никакого inferred count или fabricated DAG.

## Recovery, rollback, CI

Тесты typed IPC auth/stale projection/duplicate command, missing legacy
fields, RU/EN, reduced width and keyboard navigation, collapsed
details, switching projects, selected actual per-project limit,
unknown CI/commit, no_change, conflict, failed reviewer, stop,
recovery, saved-state exact revision. Disable opt-in without deleting
drafts or history. Проверки и UI тесты только CI по AGENTS.
