# План 206.4 — IPC и UI: дашборд с Королевами по проектам

## Scope

`desktop/evohime-electron` (main, preload, renderer), документация:

- **Дашборд Улья.** Секция «Состояние улья» показывает миры-проекты: у каждого
  своя Королева, число агентов и активных задач, сетка департаментов и список
  активных агентов (данные — расширенный `HiveStateSnapshot` из 206.2).
  Выбор проекта переключает вид; пустой список даёт нули без ошибки.
- **Настройки.** Редактирование проектов: добавить/удалить checkout, имя,
  допуски (чтение/правка/команды/commit/push), флаги Self-Tools и автономного
  Pulse; `eva_workspace_path` присутствует только как кнопка «добавить
  self-development checkout как проект». Изменения через существующую
  `core.setHiveSetting` (новые поля из 206.1), перезапуск Core при смене
  настроек — как сегодня для ключа провайдера, не требуется.
- **Бюджет.** Секция бюджета получает per-project разрез расхода и dispatch-
  счётчиков; глобальные потолки остаются общими и подписаны как общие.
- **Документация.** `docs/architecture/hive.md` (разделы «Разрешения
  проектов», «Автономность Королевы», Self-Development Loop),
  `docs/current-state.md`, `docs/hive-architecture.md` — описание модели
  «проект = мир»; удаление описания special-пути `primary_workspace_path`.
- **Release.** Поднятие `release-versions/hive.txt` (+1 от `origin/main`),
  секция в `release-notes/hive.md` с пользовательской формулировкой; при
  изменении Electron shell — соответствующий модуль UI-bundle по правилу 14.

## Зависимости

- **Blocking:** [План 206.0](./206-0-hive-per-project-queen.md), 206.1–206.3.
- **Optional:** [План 203](./203-0-core-service-migration-and-cleanup.md).

## Изменяемые контракты

- `desktop/evohime-electron/src/shared/api.ts` и генерируемые IPC-типы
  (`npm run check:protocol`);
- компоненты дашборда Улья (состояние, настройки, бюджет);
- документация и release-метаданные.

## Готовность

- `npm run check:protocol`, `npm run typecheck`, точечные `npx vitest run`
  затронутых файлов — зелёные;
- документация не описывает удалённый special-casing; ссылки целостны;
- release-метаданные проходят `pre-push-check.ps1` перед пушем.
