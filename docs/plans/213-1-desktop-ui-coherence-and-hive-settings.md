# 213.1. Контракт состояния и матрица интерфейса

Вход: [213.0](213-0-desktop-ui-coherence-and-hive-settings.md). Blocking: утверждённый overview и актуальные исходники. Optional: изменения 194/205/208/209, если их typed-регистраторы уже реализованы.

## Контракт

Составить короткую таблицу «поверхность → компонент → IPC owner → состояние → действие → тест → статус». Опора на текущий `desktop/evohime-electron/src/renderer/src/`:
- Улей: `OperationsPanel.tsx` (`HiveDashboard`), `HiveExecutionBackendSettings.tsx`, `HiveProjectInstructionEditor.tsx`, `HiveCatalogDropdown.tsx`, `hive-settings.css`, `hive-catalog.css`, `components/hive/HivePulseScene.tsx`.
- Основной shell: `App.tsx`, `ProjectSidebar.tsx`, `SidebarResizeHandle.tsx`, `ProjectSettingsDialog.tsx`, `HomeScreen.tsx`, `TaskTimeline.tsx`, `EvaCompanion.tsx`, `ModelPicker.tsx`, `PermissionModePicker.tsx`, `ContextIndicator.tsx`, `ChatSummaryPanel.tsx`.
- Общие настройки: `SettingsModal.tsx`, `ProviderForm.tsx`, `AppearanceSettingsPanel.tsx`, `general-settings-layout.css`, `interface-finish.css`, `i18n.ts`.
- Остальные поверхности: `ScheduledPanel.tsx`, `ActivityObservationPanel.tsx`, `LocalObservationPanel.tsx`, `PlanReviewPanel.tsx`, `OverviewPanel.tsx`, `ListeningPanel.tsx`, `WorkbenchPanel.tsx`, `TracePanel.tsx`, `AgenticBrowserSessionPanel.tsx`, `RecoveryBanner.tsx`, `UpdaterApp.tsx`. Там, где текущая аудитная сессия не дала evidence, сначала воспроизвести на синтетической fixture и решить, нужно ли изменение.
- Сохранить канонические UI tokens существующих CSS: цвета статусов, текст, spacing, focus, density, theme, reduced motion; не добавлять второй дизайн-системный owner.

Деление состояния:
1. Runtime: текущий проект и его права/пауза, global autonomy, исполнитель, модель, лимиты, admission, активные агенты/ожидающие задачи, ошибки и события — только авторитетный подтверждённый IPC snapshot/events.
2. Презентация: выбранный проект для просмотра, раскрытые секции, активная вкладка, фильтр, scroll, ширина колонок. Выбор сохранять в рамках оболочки по стабильному project_id, не менять runtime project binding при обычной навигации. Не хранить секреты или дубли настоящих настроек.
3. Draft: редактор прав, инструкций, исполнения и лимита может иметь только локальный черновик с явным действием сохранения в существующий owner. Состояние «сохранено» только по подтверждению актуального project_id/запроса, ошибки остаются видимы. Не изменять уже действующие режимы тихо.
4. Состояние данных: известный ноль ≠ неизвестно ≠ недоступно ≠ устаревшие последние подтверждённые. Для модели отдельно API и Codex CLI, окно/время наблюдения, отсутствие reset не выдавать за точное время. Не объединять Chat/Hive scopes или разные проекты.

Проверить U04: `selectedHiveProjectId` и fallback, повторную mount/смену workspace, удаление выбранного проекта и reconnect. U05: `selectedHiveActiveAgents` vs глобальный счётчик/предел, `hiveActivitySummary` по projectId, журнал может быть глобальным — проверить, не гадать. Сопоставить типизированные события отказа до запуска, запущенной задачи, ошибочного назначения, partial и completion. Если нет нужного evidence, UI прямо сообщает ограничение, разбор runtime относится существующему плану.

## Инвентарь экранов и границы доказательства

Live = визуальное наблюдение в установленном UI 545, source = обнаруженный компонент, fixture = требуется синтетическая проверка. Ничего не запускалось ради снимков; опасные действия, секреты и личные данные не открывались.

| Семейство | Live | Обязательная доработка охвата / fixture |
|---|---|---|
| Оболочка / проекты / обычный чат | Главная с пустым чатом и sidebar, диалог создания проекта (отмена), меню выбора модели/режима доступа; навигация, отсутствие задачи | Project edit/delete confirmation, личный и проектный чат, поиск/архив/переименование, сообщения длинные/ошибка/пауза/queued/approval/parallel, composer attachments, replies, markdown, code, images, клавиатура и unread states |
| Улей | Две карты проектов, активность/сводка/правая панель настроек, модальное окно Projects/Providers/Limits, idle/off, два видимых прежних отказа | Pending save, no backend, paused/admission, 16/28 агентов, 240 modules, ошибки, просроченный snapshot, active animation; не создавать реальные задачи для снимков |
| Общие настройки | Внешний вид, провайдер и модели (API), генерация изображений, распознавание речи, интеграции, безопасность; расширенные вкладки внешние агенты, триггеры, навыки, каталог инструментов, диагностика. Проверен переход по вкладкам; не все вложенные раскрытия и populated states. | Вложенные backend options, поиск/не найдено, сохранение/ошибка, длинные и пустые списки, подтверждения/опасные операции, masked secrets, доступность, локализация, тема и масштаб |
| Планирование, ревью, память, слух | Запланировано/наблюдение empty, ревью empty, память/Pulse, слух с отсутствующим устройством/неподключённым listener, нижние политики | Расписание и история running/done/error, review diff и роли с синтетическими данными, память/подтверждение/конфликты, подключённый listener, editing/privacy/no-device/permission denied |
| Context / Workbench | Пустые панели без активной задачи/чата; кнопки меню и закрытие | Populated real-data-style fixture, графики/категории/кеш/trace, файловый просмотр, журнал и side pane resizing, доступность |
| Встроенный браузер / recovery / updater | Не открыт: риск восстановленных личных вкладок и нежелательных изменений состояния; source inventory only | Synthetic blank/new tab, tab binding/unbinding, navigation/error/permissions, restore, update progress, rollback, health and exit; никаких частных URL или реальных действий |
| Android | Не снимался | Сопоставимые экраны на портретном/ландшафтном телефоне, клавиатура, системные диалоги, доступность, сценарии разрешений, offline и фоновое выполнение |

Перед каждой волной сверить существующие screens/routes/actions по исходникам, включая редкие навигационные и recovery states. Добавлять в эту матрицу подтверждённые находки, не объявлять полную live-проверку всех runtime states. Синтетическая fixture нужна не для имитации фактических пользовательских результатов, а для визуальной/поведенческой приёмки.

## Verification и rollback

- [ ] Для каждой поверхности записаны доступные действия и состояния loading/empty/ready/disabled/error/disconnected, pending save, long strings.
- [ ] Список подтверждённых и неподтверждённых дефектов актуализирован без публикации личных снимков; тестовые fixtures обезличены.
- [ ] Контракты, IPC и security не расширены; при необходимом типизированном изменении owner согласован и тестируется обеими сторонами (без нового механизма).
- [ ] `git diff --check`, проверка ссылок; docs-only версии не меняются, CI по правилам репозитория.

Recovery: reconnect загружает свежий IPC snapshot, stale result не применяется к другому projectId. Rollback только презентационные записи, не существующие данные. Release evidence: факты этой инвентаризации, baseline SHA, матрица; отсутствие выполнения UI-кода обозначить честно. 
