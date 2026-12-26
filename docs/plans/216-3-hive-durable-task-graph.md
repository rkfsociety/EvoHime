# 216.3. Наблюдаемый граф исполнения и единая проекция Улья

Blocking: [216.2](216-2-hive-durable-task-graph.md), существующие
authorized Core IPC и task-owned event journal. Optional: 213 (UI
редизайн), 194/205 (existing task/run history).

## IPC и интерфейс

Расширить существующий typed Hive/work-item и run-history snapshot,
не добавлять прямой доступ renderer к SQLite, Git, model provider или
новый scheduler. Projection формируется только из Core accepted
revisions, assignment/lease receipts, dependencies и actual status.
Показать связи выполнения отдельно от карты модулей проекта (215);
отсутствие карты не должно скрывать текущий run. Граф наблюдений
не является новым разрешением или командой для планирования.

- Лаконично RU/EN: цель, выполняется/ожидает зависимости/проверяется/
  принято/нужна правка/блокировка/остановлено; причина ожидания
  (зависимость, реальный допуск, известный cooldown, approval,
  конфликт, unknown outcome). Точное различие предложенных,
  зарезервированных и фактически работающих исполнителей.
- Прогресс: принято обязательных узлов / объявлено обязательных;
  при изменении допустимой revision явно обозначить обновлённый
  план. Это покрытие задач, не процент фактического времени,
  качества или ожидаемой стоимости. Не рисовать ложный ETA.
- Показать выбранный потолок проекта, действующий transport cap,
  observed active peak и реальное ограничение; Auto не равно
  текущему available count. При отсутствии provider telemetry
  показать неизвестно, не ноль/не «свободно». Токены/время:
  логический model turn/transport ACK/provider receipt раздельно,
  estimated vs actual, wall duration vs sum child duration;
  отсутствующие receipt отмечаются неизвестно.
- Одна карточка run и доступ к exact истории/артефактам по
  существующим owner/auth gates, без дублирующей вкладки.
  Сохранить выбранный узел, scroll и focus при обновлении;
  bounded snapshot/retention/revision и прекращение polling
  при закрытии. Отдельная визуализация активного процесса не
  означает активность или факт результата.
- Stop/pause/approval идут исключительно по существующим
  authorized lifecycle handlers; UI не редактирует durable
  checkpoint/status/dependencies и не инициирует скрытый retry.
  Упавший/unknown node не выдаётся за принятый из-за карточки.

Privacy: в общих events только ограниченные ID/phase/status/reason
из закрытого набора, счётчики и redacted reference. Сырые промпты,
рассуждения, ключи, private paths, raw logs/args и artifact contents
не включать в общую телеметрию; детализация по существующим gates.
Для путей без фактической runtime-интеграции projection честно
сообщает unavailable/legacy, не симулирует граф.

## Verification, rollback и release evidence

CI: synthetic snapshots двух независимых волн, blocked deps,
partial/success distinction, restart replay same revision, stale
event, redacted projection, unknown telemetry, cancel pending,
unavailable backend; оба языка, keyboard/focus/navigation,
узкие/широкие окна, no double polling. Проверить, что ни
snapshot, ни изменение фильтра не вызывают модель/execute.
Верифицировать Core IPC и UI только через CI, затем установленный
артефакт по согласованному живому тесту. Rollback возвращает legacy
проекцию/feature availability, не отменяет реальные задания и не
удаляет checkpoints. Release evidence фиксирует exact modules/SHA,
checks, доступные пути и ограничения поддержки.
