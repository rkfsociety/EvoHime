# 213.4. Проверка визуала, поведения и поставки

Вход: [213.3](213-3-desktop-ui-coherence-and-hive-settings.md). Blocking: code/test changes и доказательства U01–U17. Optional: реальная приёмка Android/Windows после совместимого релиза и разрешённого обновления.

## Использовать существующие средства

`desktop/evohime-electron/scripts/capture-desktop-studio.mjs`, `hive-studio.html` / `hive-studio-app.tsx`, `settings-studio.html` / `settings-studio-main.tsx`, `updater-studio.html`, `vite.studio.config.ts` и workflow `.github/workflows/ui-bundle.yml`. На baseline CI уже снимает 1440×900, 900×720 и 640×720 для трёх вкладок Улья, проверяет границы диалога, horizontal overflow, доступ скролла и геометрию переключения вкладок; общие настройки, 16 агентов и 240 модулей проверяются отдельными сценариями. Артефакт `desktop-studio-visual` зарегистрирован для run 51970866819 (иной SHA, обнаружена метаинформация, сами PNG не проверены в аудите). Это синтетический стенд, не реальный пользовательский runtime.

Расширить именно этот harness, не делать новый parallel UI preview или локальную сборку. Добавить fixtures 0/1/2/много проектов, длинные RU/EN labels, два backend (Codex/API), известные/unknown/недоступные лимиты; status pending/saved/error, paused/off/autonomy running, несколько проектов с независимым журналом. Для оставшихся экранов — синтетические данные через existing fixture IPC, никакие реальные model requests, учетные записи, доступ к проектам или paid effects. Если существующий стенд не охватывает компонент, добавить ограниченный dev-only fixture без state ownership.

## Матрица приёмки

| Сценарий | Размер/условие | Gate |
|---|---|---|
| Улей проекты | 2560×1392, 2048×1113, 1920×1080, 1440×900, 900×720, 640×720 | оба проекта/основные действия доступны, выбранная деталь и scroll предсказуемы, header стабильный |
| Исполнитель + лимиты | те же, Codex/API, pending/failed save, no quota/reset | Apply виден на обычном viewport, safe retry, отсутствие дубликатов длинной сводки, честные known/unknown |
| Переходы и scope | 2 проекта, screen round-trip, refresh/reconnect, remote error | selected project stable, no mutation/implicit task, правильные scopes и причина |
| Карта / Activity / Summary | 0/1/16/28+ synthetic, 240 modules, long labels | читаемая карта, no fake activity, bounded scroll, no clipping/overlay |
| Shell / chat / panels | empty, long answer/tool output, open context/workbench, resize, 90/100/110%, RU/EN | no dead zones/overflow, controls keyboard-visible, no duplicate execution block |
| Общие настройки / задачи / наблюдение / recovery | common + advanced, theme variants, ready/empty/error | доступ к старым функциям без лишней технической перегрузки, безопасные состояния, no surprise effects |
| Modal/menu/form | create/edit synthetic project, model/access picker, risky confirmations long RU/EN | opaque readable modal, accessible focus and Escape, safe cancel, no changes during view, explicit disabled reasons |
| Review/Memory/Listening | empty/ready/disconnected/permission denied/synthetic history | user decision first, coherent labels, no false health/ready, danger zone, localization |
| Browser/updater/recovery | synthetic blank/error/binding/manifest/progress/recovery | no private data, exact real states, no automatic consent, no unknown-as-success |
| Android parity | small phone portrait/landscape, touch/keyboard, system dialogs | только подтверждённые смысловые соответствия, ≥48 dp targets, no desktop-only clutter |

Автоматизируемые проверки: Playwright bounding rect + screenshot dimension/size, доступность по role/name и tab order, no horizontal overflow (>2 CSS px), отсутствие перекрытия primary action и scroll, сохранение выбранного projectId/положения при navigation, disabled/saving/error transitions, checks no IPC mutation from opening/closing controls/no extra model dispatch. Contrast/размеры/visual density — измерение и ручной визуальный review снимков, не только «CI зелёный». Снимки в CI именовать по экрану, состоянию, viewport и locale; описывать что изменилось и что осталось непроверенным; не использовать автоснимки пользовательского окна/личные данные.

## Приёмка и выпуск

- [ ] Сопоставить тесты с U01–U17; каждое исправление подтверждено свежими source/evidence, либо точный proof недоступности и owner существующего плана.
- [ ] Сравнить before/after screenshots одинакового размера/locale/theme по каждой волне полного редизайна и проверить единство typography/spacing/navigation/control/status tokens; не закрывать дефект по одному unit test или наличие PNG. CI visual artifact скачать/просмотреть при возможности, иначе явно указать что просмотр не выполнен.
- [ ] Сохранить регрессии `hive-dashboard.test.tsx`, `hive-codex-backend.test.tsx`, `layout-responsive-contract.test.ts`, `settings-modal-layout-contract.test.ts`, `settings-modal.test.tsx`, relevant existing chat/project/automation/scene tests; обновить только подтверждённые expectations.
- [ ] Перед push выполнить разрешённые некомпилирующие проверки по AGENTS.md (diff, pre-push check, версии, CI gates). UI bundle source edit → +1 версии и короткий release note, Android только при реальной Android source правке; docs/tests/CI-only версии не повышать. Дождаться всех блокирующих CI/manifest.
- [ ] Установленная совместимая версия проверяется после успешного CI только в разрешённой сессии; реальное окно/размер, RU/EN, два проекта, щадящий подход, без изменения прав и запуска работы для визуального обзора. Не считать непроверенное устройство принятым.
- [ ] Перенести итоговый контракт в `docs/ui-design.md`, `docs/architecture/shell-ui.md`/Hive при нужной границе, `docs/current-state.md`, `docs/release-evidence.md`; обновить `site/development/records.json` RU/EN, `testing.json` при тестировании; сайт только по фактическим опубликованным функциям.
- [ ] Закрывать план только после проверенного результата/подтверждённого выпуска и актуализации канонических документов; незавершённое evidence не удалять.

Rollback: вернуть конкретную UI-волны task-only коммитом и повторить штатный CI/release gate, сохранив состояние пользователя и действующие защитные контракты. Обработать ошибку релиза существующим recovery; запрещено локально собирать, подменять бинарники или ослаблять CI/permissions ради зелёной метки.
