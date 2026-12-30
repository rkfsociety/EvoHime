# 220.3 — Ручная настройка и подписанный API

Статус: В исходниках подготовлен отдельный owner-grant и signed MCP/CLI transport для exact-project list/create/revise/pause/retire поверх существующего Core specialist owner. CI и ручная проверка ожидаются; это не подтверждает доступность установленной версии. Android-экран и шаблоны отложены.

Blocking: [220.1](./220-1-hive-project-specialists.md), [220.2](./220-2-hive-project-specialists.md) для допуска запуска, существующее authenticated Shell/typed IPC и согласованные возможности external assistant. Optional: 213 визуальная композиция, 218 проекция статуса. Нельзя показывать включённую возможность при отсутствии backend.

## Owner CRUD и IPC

3. Narrow owner access: новый typed Core IPC hiveProjectSpecialists list/get/create/revise/set_active/retire, по образцу hive_project_instruction.rs (same exact registered project + binding/expected revision), через trusted shell UI. No generic arbitrary registry/tool mutation. Signed external API отдельный explicit category/scope, request+receipt exact own grant/project/id/revision/content digest, no arbitrary route or owner claim, no secret keys or raw foreign instructions/history. Для чтения external metadata sufficient; собственный созданный disposable test record may verify exact hash; owner UI can read editable actual text. Старые full grants не расширять молча; отдельное однократное подтверждение scope при необходимости. Ни создание, ни редактирование, ни активация специалиста не запускают модель/Улей.

## Интерфейс Windows

4. UI Windows: desktop/evohime-electron/src/renderer/src/OperationsPanel.tsx:6198 existing HiveProjectInstructionEditor. Рядом compact project-specific Specialists editor: list (имя, назначение/тип, модель, приоритет, активен/пауза), create/edit dialog with instructions, model/effort from configured backend/catalog, validation/revision conflict, no templates/import/specialist global page. API pattern shared/api.ts:2048–2051,2283,2921; main/shell-bridge.ts:1554–1557 plus existing typed validation. UI disappears/refreshes on selected project change; no backend configuration changes global, no secrets. MVP Windows first; Android separate follow-up after matching portable runtime and equivalent acceptance, no claim of Android support.

### Продуктовая компоновка

В выбранном проекте Улья отдельный компактный раздел «Специалисты». Никаких новых глобальных навигационных панелей. Пустой список объясняет, что Королева продолжит динамическое делегирование. В таблице читаемые поля: имя, назначение, модель (или «наследуется»), приоритет, индикатор активен/занят/пауза/недоступен; действия создать, редактировать, пауза, архивировать. В форме — имя, назначение/тип, многострочная инструкция, допустимая текущим backend модель и effort с явным наследованием, приоритет. Подтверждение сохраняет конкретную ревизию, не запускает модель. Ошибки выбора/конфликта отображаются понятным русским и английским сообщением; сохранять черновик при отказе. Не показывать fake progress при pending. Карточка фактического задания показывает имя специалиста и причину выбора, а также реально подтверждённую модель, не только исходное намерение. При отсутствии данных unknown. Пользователь может различить неподтверждённое состояние и реально занятый runtime.

### Security и recovery

Не использовать старый generic profile panel как авторитет незарегистрированного scope. Валидация в Core, UI не читает SQLite напрямую. API не допускает произвольный ID чужого проекта, неверную ревизию, неверный digest или scope grants; наличие инструмента в списке не означает право. При request timeout проверять тот же UUID receipt, не начинать повторное создание. Проекции metadata-only, instruction доступна владельцу в редакторе и при явно разрешённой операции точного project scope; секретов/чужих журналов нет. При смене проекта сбросить отображаемые данные, сохранить изолированные черновики только по ID проекта либо предупредить о несохранённом. Сохранение/активация не стартует Улей. При rollback интерфейс скрывает неподдерживаемые настройки, сохраняет данные; старые версии не делают предположений о праве.

## Signed MCP source slice

`allow_project_specialists` — отдельное явное разрешение владельца. Старые
гранты читаются как `false`; изменение другой категории его не включает.
MCP-инструмент появляется только после ответа Core о точном доступе проекта.
Core проверяет текущую ревизию гранта, Ed25519 challenge проекта, точный ID
зарегистрированного проекта, соответствие операции действию и UUID операции
перед вызовом существующей транзакции владельца специалистов. `list` возвращает
только метаданные без текущей инструкции, модельной политики и каталога маршрутов. `create`/`revise` используют имеющуюся квитанцию владельца и
CAS ревизии; `pause`/`retire` сохраняют инструкцию и меняют только состояние.
Настройка не запускает модель. CI и ручная проверка установленного приложения
ещё не выполнены.

## Verification

- [ ] Реальное UI/IPC list/create/revise/pause/retire: валидный scope и stale CAS, смена проекта A→B и обратно, дубликаты имени, длинные инструкции, неприемлемая модель, отказ/черновик, no launch.
- [ ] Список реально доступных моделей только из проверенного backend каталога; explicit inherit, без silent fallback, без изменения глобального выбора.
- [ ] Подписанный API exact grant/project/id/revision, positive own operation и отказ чужому scope, повтор с тем же UUID, receipt; no automatic broadening on update.
- [ ] Windows acceptance screenshot, компактный интерфейс, RU/EN, доступность. Не заявлять Android до соответствующей реализации/приёмки.
