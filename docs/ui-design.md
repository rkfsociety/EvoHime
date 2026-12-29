# EvoHime desktop UI — дизайн и поведение

Обновлено: 2026-12-23.

## Продуктовая модель

Основная поверхность строится вокруг трёх постоянных уровней:

1. **Глобальная навигация** — чат, расписание, обзор, состояние Евы,
   продолжения, анализ, речь и задачи для человека. Ревью планов и составные сценарии
   доступны через обычный чат, отдельных вкладок для них нет. Навигация
   представлена компактной вертикальной панелью значков с доступными
   accessibility labels и tooltip.
2. **Рабочий контекст** — выбор workspace, создание диалога и дерево чатов:
   каждый проект раскрывается и показывает свои чаты, отдельная группа хранит
   чаты без проекта. Эта колонка не смешивается с глобальными инструментами.
3. **Рабочая область** — выбранный раздел; в чате сохраняются история, решения
   по разрешениям, выбранный provider/model и быстрые дополнительные панели.

Профиль и настройки находятся в нижней части левой области. Глобальные
разделы не спрятаны внутри меню профиля.

## Основной shell

- App.tsx владеет только UI-навигацией и presentation state.
- ProjectSidebar.tsx отображает дерево «проект → чаты»: проекты из
  workspace.list раскрываются и показывают свои чаты, у чатов без проекта
  отдельная группа; открытие чата попутно выбирает его проект. Используются
  workspace.list, workspace.select, workspace.pick, chat.listAll,
  chat.remove.
- TaskTimeline.tsx отображает transcript и composer. История событий разговора
  сохраняется целиком в projection; начальная загрузка и автоматическая
  подгрузка старых страниц при прокрутке вверх ограничивают размер запроса,
  но не удаляют уже полученные события. Рассуждения остаются раскрытыми в
  исходном порядке между отдельными свёрнутыми группами действий.
  Выбор workspace
  перенесён из composer в context rail; composer явно показывает текущую папку
  и сохраняет permission, provider, model, attachments, web-search и start/stop
  actions. Файл из проекта остаётся относительным путём, а файл из любого
  другого места renderer передаёт байтами в workspace.stageAttachments; main
  кладёт его в `.evohime/uploads`, чтобы Core мог прочитать `uploads/...`. Context usage и состояние репозитория (ветка, счётчики изменений)
  показывает сводка чата, поэтому в composer они не дублируются.
- SettingsModal.tsx использует tabs/tabpanel ARIA contract, переключение
  вкладок клавишами стрелок и Escape для закрытия.
- TracePanel (панель «Контекст» с аналитикой, Raw-трейсом и экспортом),
  WorkbenchPanel и browser session остаются вспомогательными поверхностями и не
  владеют состоянием Core.
- Индикатор «Контекст» в верхней панели показывает реальное заполнение окна и
  кеш по последнему обращению модели; нажатие открывает аналитику источников,
  динамику, сжатие контекста и вклад агентов Улья.

## Навигация и клавиатура

- Sidebar разделён на icon rail и contextual workspace/chat column.
- У каждого значка есть доступное имя и title; активный раздел получает
  отличимое, но сдержанное выделение.
- Ctrl+K / Cmd+K создаёт новый диалог и передаёт фокус в composer.
- Ctrl+, / Cmd+, открывает настройки.
- Escape закрывает открытые меню/диалоги согласно локальному владельцу.

## Composer

Composer является единой стеклянной панелью с тремя уровнями: просторное
автоматически растущее поле ввода, компактный ряд инструментов и нижняя строка
настроек. В пустом чате логотип, приветствие, composer и рекомендации собраны в
один блок, который центрируется немного выше середины рабочей области; в
активном чате composer остаётся прижатым к нижней границе.
Выбор провайдера, модели и усилия размышления отделён от доступа и изоляции
визуальным ритмом; массивные подложки контролов не используются.
Карточка текущей цели закреплена над композером, в том числе в пустом чате, и
скрывается только после того, как Core отметит цель выполненной.
Модель и усилие размышления имеют отдельные независимые контролы. Композер
использует понятные иконки с tooltip/accessible label вместо мелких заголовков;
иконки стоят рядом со значениями, а не над ними. Провайдер, модель и
рассуждения находятся слева, доступ и изоляция — справа; значения доступа и
изоляции остаются видимыми и читаемыми. Шрифт элементов управления увеличен до
комфортного размера. Кнопка отправки — выразительная фиолетовая кнопка с
градиентом и мягким свечением; она находится в ряду инструментов, а остановка
доступна отдельно во время работы задачи. Ряд переносится при нехватке места,
черновик можно подготовить заранее. Под панелью показывается ненавязчивый
статус Евы: работа, ожидание или недоступность Core.
Короткие переходы учитывают системное уменьшение движения и настройку
«Уменьшить анимацию» в приложении. Фокус клавиатуры остаётся видимым.

Выбранные провайдер и модель запоминаются по профилю, усилие размышления
(включая «Максимальный») — между запусками; открытый чат восстанавливает
свои сохранённые параметры. Изоляция по умолчанию сохраняется по папке.
Доступ для чатов без проекта сохраняется отдельно в `workspaces.json`;
права проекта не наследуются обычным чатом. При отсутствии или повреждении
записи применяется режим подтверждения. Режим цели и веб-поиск остаются
одноразовыми переключателями запроса, вложения — состоянием черновика.

## Визуальные токены

- Dark baseline: глубокий slate фон, слегка отличимый surface для sidebar,
  основного содержимого и cards; light theme использует нейтральный светлый
  canvas.
- Accent используется для active navigation, focus и основных действий; success,
  warning и danger показывают состояние, а не декор.
- Радиусы 8/12/18 px; отступы основаны на шаге 4 px; интерактивные элементы
  имеют target примерно 36–42 px.
- Контент не растягивается на всю ширину: сообщения и composer имеют
  читаемую максимальную ширину.
- Тени используются только для overlay/dialog и основных интерактивных
  поверхностей; обычные панели различаются прежде всего поверхностью и
  границей.

## Адаптивное поведение

- Корень использует размер реального viewport; CSS не задаёт минимальную
  ширину, превышающую фактическую область окна.
- При ширине до 1180 px панель «Контекст» (TracePanel) становится overlay.
- При ширине до 980 px Workbench/Browser становятся bounded drawer.
- При малой высоте уменьшаются вертикальные интервалы и навигационные hit
  areas остаются не менее 37 px.
- Sidebar может сворачиваться до icon rail; в свёрнутом состоянии сохраняются
  глобальные destinations, профиль и настройки.
- Settings на узкой области перестраивают navigation tabs горизонтально.

## Границы и честность UX

- Renderer не придумывает runtime-status и не выводит решение об approval.
- Status labels должны отражать значения, пришедшие из Shell/Core; неизвестное
  состояние не представляется как «выключено» или «успешно».
- Projects/chat history ограничены существующими shell APIs; интерфейс не
  симулирует возможности, которых нет в Core.
- Отдельной вкладки составных задач нет; каталог, запуск, status и cancel
  workflow принадлежат Core и доступны через агента в чате. UI не предлагает
  редактирование графа и не обещает запуск шаблонов без совместимого Core
  executor.
- Никакие изменения в этом UI pass не меняют Core command semantics,
  permission checks, durable state или IPC schema.

## Проверки

Обязательные автоматические gates:
- npm run check:protocol
- npm run typecheck
- npm test
- npm run build
- npm run check:bundle
- module-router and compatible-manifest CI

Для завершённого визуального acceptance отдельно проверяются реальные
Electron screenshots на Windows: 1360×860 и 1100×760; dark/light themes;
collapsed/expanded rail; Trace + Workbench + Browser combinations; long prompts
and long tool output; settings dialog; keyboard navigation. Размер 1100×760 —
минимальный размер основного окна: меньшая область не обеспечивает читаемую
одновременную компоновку sidebar, верхней панели, сводки и composer.
Static CSS contract tests не заменяют этот runtime screenshot audit.

## Адаптивность и проверка

- Иконки контролов композера стоят в одной строке со значениями. При нехватке
  ширины контролы переносятся, а длинные значения сокращаются многоточием.
  Длинный путь в верхней панели сокращается.
- Сводка и рабочая панель допускают перенос длинных идентификаторов. Контент
  настроек прокручивается в пределах доступной области.
- Основное окно рассчитано на минимальный размер, заданный Electron.
  Узкие CSS-компоновки также используются при масштабировании интерфейса.
- При визуальной проверке проверяйте открытие меню композера, видимость
  клавиатурного фокуса, автоматический рост поля, перенос инструментов,
  прокрутку панелей и обе цветовые темы. CI подтверждает
  сборку и тесты, визуальная проверка требует запущенного Electron.
## Инспектор контекста / Context inspector

- Текущий контекст и расход разделены: текущий объём — входные токены последнего сопоставленного запроса (task, iteration, model, event order) или явно помеченная оценка Core до ответа; накопленные вход/выход/кеш остаются отдельной статистикой. Кеш — доля фактического входа того же запроса, а не процент от окна.
- Категории — оценочные веса Core. Если их сумма превышает наблюдаемый объём, интерфейс пропорционально распределяет целое число токенов; если меньше, остаток отображается отдельно. Неизвестные категории и пределы не превращаются в ноль. Системные инструкции пока могут поступать общей категорией, без вымышленной детализации AGENTS.md/MCP/skills.
- Desktop использует существующие model.context/model.trace и историю чата: treemap, категории, динамика (добавленные положительные оценки категорий, всего, кеш). На Android Portable Core добавляет bounded numeric projection к существующему usage_start по фактическим сообщениям и схемам инструментов перед вызовом провайдера; FallbackEstimator оценивает текст, без попыток считать base64 токенами изображения. Android существующий usage JSON хранит до 32 последних запросов; повторное открытие инспектора не обнуляет историю, устаревшие записи без projection отображаются как неизвестные. Макс. контекст модели на Android не вычисляется из расхода и остаётся неизвестным, пока доступный контракт его не предоставляет.
- Raw на Desktop показывает исходный трейс; Android Raw показывает числовую проекцию контекста (без содержимого запросов), кнопка экспорта использует существующий экспорт полного чата/трейса с журналами. Данные провайдеров и оценки не смешиваются. Сжатие отмечается, когда соответствующий сигнал представлен в телеметрии.

EN: the current request input is distinct from cumulative input/output/cache. Category weights are Core estimates reconciled to the displayed total (explicit unallocated residual); unknown values remain unknown. Desktop uses existing trace projections; Android uses the existing portable usage event and persisted bounded history, with no raw prompts or secret values in the numeric projection. Android context window capacity and unavailable granular instruction categories are explicitly unknown.

Дополнение об изоляции: контекст выбирается по текущему идентификатору чата и
последней задаче; пустой чат не читает глобальный поток. Текущая модель берётся
из композера, а измеренная — из события запроса. При несовпадении истории
показывается ожидание данных без подстановки предыдущей модели. Привязка
контекста и расхода учитывает поколение Core и идентификатор запуска.
История одного чата сохраняется; график относится к выбранной модели,
агенты отображаются отдельно. Raw и экспорт находятся в заголовке.

EN: an empty chat never consumes the global telemetry feed. Current values
match the active chat, turn, Core session/run and composer model. Previous
model records remain in this chat's raw history. No measured cache or
context values are fabricated before the first matching request.
## Живая Ева / Live Eva

Локальный анимированный персонаж расположен слева от поля сообщения, отдельно от фирменного лотоса. SVG на ПК и Canvas на Android используют многослойную векторную иллюстрацию с волосами, веками, глазами и корпусом, вдохновлённую уже используемым портретом Евы. Это стилизованный векторный образ, а не готовый Live2D/многопозовый художественный риг. Дыхание, моргание, движения волос, взгляд на локальное движение указателя/касание и простые позы выполняются исключительно локально. Никаких запросов к модели, новых полномочий, системных перехватчиков ввода или параллельного runtime.

Состояние персонажа — презентационная проекция событий текущей задачи: ожидание, анализ, инструмент, Улей, формирование ответа, ожидание решения, завершение или ошибка. Завершение частичного Android-результата не показывается как успех. Тап/нажатие открывает короткую локальную подсказку. Стабильные переходы текущего состояния также показывают автоматическую реплику на 3,2 секунды; обычные сообщения ограничены одним показом за 6 секунд, важные исходы и ожидание решения имеют приоритет. При смене состояния старая реплика исчезает; скрытие или отключение отменяет таймеры. На Android текст помещается в зарезервированной части существующей сцены композера, не перекрывая ввод и переписку. На ПК облачко не перехватывает указатель. Никаких запросов к моделям или сырых данных инструментов. Внешний вид использует существующие настройки: видимость персонажа, размер, интенсивность движения; ПК также соблюдает reduce motion, Android — системное отключение анимации. Невидимый Android View прекращает перерисовку. Лотос остаётся неизменным. Живой визуальный тест на устройствах требуется после CI.

EN: local character near the composer, separate from the lotus brand, driven by existing task/agent events. Stable state changes display a short local message, with a six-second cooldown for routine activity and priority for important outcomes. The Android label sits within the reserved stage. The canonical portrait currently replaces the vector art where available; not a full-body production rig. Visibility, size and motion are local preferences; no additional provider calls or global input hooks.


The idle avatar enters a local resting pose after 45 seconds with no active task and wakes on interaction or real task activity; this is not a Core sleep state. Hidden/disabled and reduced-motion views suspend motion. The compact composer shrinks the character on narrow Android layouts or while the keyboard is visible. Desktop queue state comes from existing task events. Android historical pacing may indicate waiting but is not proof of a provider quota limit. Current per-task live event streams do not expose every provider retry/backoff (desktop records these only in model-trace.jsonl). The character does not guess whether a wait is due to a quota or network.

Context inspector and local companion release evidence (22 December 2026): [UI 0.0.0476 CI](https://github.com/rkfsociety/EvoHime/actions/runs/51194233471) and [Android 0.0.160 CI](https://github.com/rkfsociety/EvoHime/actions/runs/51191853531) passed. This does not substitute for visual acceptance or animation load measurements on real devices.


### Android: Windows visual reference (23 December 2026)

The Windows desktop design is the reference, not the earlier Android navy/cyan theme. Android applies the desktop effective dark palette (workspace violet accent, slate-violet canvas/surfaces, neutral borders and muted text), restrained rounded surfaces, purple/blue primary gradient, standard native touch targets of at least 48 dp, and unframed assistant text with a distinct user bubble. Navigation remains native and adapts to narrow displays rather than copying the desktop sidebar. Existing Android dark-only presentation is not advertised as a light-theme implementation.

The companion now has a measured stage outside the editable row, left-aligned near the composer: larger in an empty conversation and compact with history, hidden when entry/IME or viewport constraints would compromise typing or conversation space. Existing size, visibility and motion preferences remain local; no new model requests or runtime owner. The observed prior phone screenshot showed a small companion inside the message input and heavy blue controls; this pass addresses that specific layout and palette discrepancy. Real Android screenshot/gesture acceptance, motion cost and remaining screen parity require device verification after publication; source assertions are not a visual test.

RU: эталон — Windows; Android получает общий тёмный стиль, сохраняя мобильную навигацию и доступные сенсорные цели. Ева располагается отдельно от поля ввода и скрывается при нехватке места. Проверка внешнего вида на устройствах остаётся обязательной.

Desktop now reserves a distinct portrait position on the left of the composer rather than placing Eva in the textarea row: an expanded local portrait on an empty chat, compact in active conversations, suppressed in narrow chat columns or unusually short windows to keep the writing area usable. The same open-eyed silver/lavender portrait, purple clothing, softened cheek shading and expressive local mouth are drawn on Android and Windows; motion/settings remain independent of model work. This is still the existing layered SVG/Canvas mechanism, not a professional authored Live2D rig. A real Windows screenshot showed the old small portrait beside the text placeholder; the change requires actual visual retest.

The permission picker uses a viewport-positioned portal aligned to the trigger's right edge and constrained to the chat pane horizontally, opening above when space permits and scrolling internally when short. The menu does not contribute to page/composer width; the native mode IPC is unchanged. Keyboard Escape restores trigger focus and arrow/Home/End moves within options. The prior Windows screenshots demonstrated horizontal page scrolling and composer displacement; tests cover anchor geometry and portal/selection/keyboard behavior, but real resized-device acceptance remains to be verified after release.

CI update (2026-12-23): UI 0.0.0478 and Android 0.0.162 published after successful [desktop CI](https://github.com/rkfsociety/EvoHime/actions/runs/51269040086), [Android CI](https://github.com/rkfsociety/EvoHime/actions/runs/51268906527), and compatible manifest verification. No physical Windows/Android visual acceptance is claimed.

### Canonical portrait companion (Windows and Android)

The original updater illustration (`updater-eva-hero.jpg`, 1040×760) is the local portrait source on both platforms. Android packages the identical Git blob, without modifying, recompressing or generating artwork. A measured crop (x250..824, y90..760) keeps the silver-lavender hair, expressive violet eyes, diamond clip and collar visible; a feathered runtime mask blends the dark background and avoids rectangular card edges. The portrait uses gentle local breathing/sway and pointer/touch displacement, state dot, tooltips and idle/reduced-motion behavior. An image load failure falls back to the existing SVG/Canvas rig. A single portrait does not expose separate eyes/hair/mouth layers; the normal portrait is not a blinking or lip-synced Live2D rig. Independent facial animation requires the agreed future layered illustration. Existing composer layout, visual size and motion settings remain separate from task execution and the lotus stays unchanged. Device acceptance remains pending release and real screenshot checks.

### Уточнение по фактическим скриншотам (23 декабря 2026)

UI 480 и Android 167 опубликованы с локальными автоматическими репликами; пользователь показал реплику на Windows в активном чате. На двух снимках видны тёмный фон портрета, одинаковое имя инструмента в сводке и хронологии, двойное завершение и повтор статуса у композера. Для портрета применён тот же контур силуэта к исходному кадру на ПК/Android с мягким исчезновением нижнего края; исходное фото не изменяется. Сводка «Ход выполнения» сохраняет состояния и время, но не повторяет уже показанные вызовы/результаты инструментов; подробная хронология сохраняет порядок и раскрытие. Повтор одного терминального перехода не создаёт ещё одну строку. Рабочий/ожидающий статус остаётся глобальным в верхней панели, локальный нижний повтор удалён; при недоступном Core остаётся явное предупреждение. Android скрывает повтор текущего последнего действия из видимой истории, сохраняя исходные события. Визуальную приёмку после CI предстоит повторить.

EN: the portrait uses a matching silhouette clip on both platforms, without changing its source image; the progress overview avoids duplicate transcript tools and repeated terminal events while preserving the ordered tool history. Android excludes the active last row already named in its header. The desktop composer no longer repeats the global working/idle status. Device acceptance remains open.

**CI результата (23 декабря, UI 481 / Android 168).** [UI 51293738472](https://github.com/rkfsociety/EvoHime/actions/runs/51293738472): 1149 тестов прошли, 10 пропущено, 0 падений; `eva-companion.test.tsx` (6), `agent-execution.test.tsx` (4) и `task-timeline.test.tsx` (27) зелёные. [Android 51293592653](https://github.com/rkfsociety/EvoHime/actions/runs/51293592653): 68 native bridge-тестов прошли, Gradle unit tests, подписанная сборка, проверка разрешений и публикация APK успешны. Pages, Rust documentation, module router, compatible manifest/cache зелёные. Реальные теги UI 481 / Android 168 опубликованы. Эти результаты подтверждают CI, а не физическую визуальную приёмку.

**Приёмка установленной версии (открыто).** На ПК: проверить актуальную версию и обновление, новый и существующий чат, переход композера, отсутствие фонового прямоугольника, читаемость реплик и отсутствие повторов при нескольких вызовах инструмента, остановку задачи и смену модели; сверить изоляцию инспектора/фактические данные. На Android: тот же короткий сценарий и работа Улья при блокировке, уходе из приложения, восстановлении сети, перезапуске; сценарии 8/24 ч остаются отдельными измерениями с журналом. Проверять только выпущенные артефакты и разрешённые бесплатные модели, не инициировать платный запрос. Обе пользовательские Windows-системы были недоступны на момент проверки CI; реальный тест ещё не выполнен. Полнофигурная художественная модель остаётся отдельной задачей.

### Повторная визуальная проверка Windows (23 декабря 2026)

На пользовательском снимке активного read-only теста (1920×1032,
LiteRouter `glm-5.3-flash:free`, максимальный уровень рассуждений)
видны оставшаяся широкая тёмная прямоугольная область вокруг композера и
двойное раскрытие: «Ход выполнения / В работе» и строка «4 действия».
Версия установленного UI на этом снимке отдельно не подтверждена; это
визуальное наблюдение, не измерение длительности, контекста или качества
ответа модели. Полный трейс пока не получен.

Причина второго раскрытия в `TaskTimeline`: под каждым пользовательским
сообщением независимо монтируется `AgentExecutionDetails`, даже при наличии
хронологической `ActivityLine`. После появления инструментов сводка теперь
не создаёт отдельную карточку: отличающиеся lifecycle-этапы и время доступны
внутри существующего раскрытия последней группы действий того же turn.
Порядок нескольких групп и ответов агента, выводы инструментов и изображения
сохранены. До появления действий отдельный ход выполнения остаётся доступен.
В финальном stylesheet внешняя область композера действительно имела
непрозрачный градиент. Наружная область теперь прозрачна, а размытие и
широкая внешняя тень рядом с портретом отключены; собственная поверхность
поля ввода и клавиатурный focus-visible сохранены. Изображение и анимации
Евы не изменены. Это исправление Windows; Android не менялся без наблюдаемого
регрессионного случая на устройстве. Добавлены DOM и CSS контрактные тесты.
UI 482: [CI 51326384401](https://github.com/rkfsociety/EvoHime/actions/runs/51326384401) остановился до Vitest на TS2339: ветка старого transcript в `useMemo` выводила отдельный тип без optional `execution`. Явный тип массива `TimelineItemDescriptor[]` восстанавливает единый контракт обеих веток без изменения поведения. UI 483 опубликован: [CI 51328338931](https://github.com/rkfsociety/EvoHime/actions/runs/51328338931), 1150 тестов прошли, 10 пропущено, TaskTimeline 27 и layout contract 22 прошли. Router, Pages, Rust docs, compatible manifest/cache зелёные. Визуальный повтор после выпуска необходим.

EN: the Windows screenshot showed the remaining outer composer gradient
and two independent progress disclosures. The final composer dock is
transparent, the editor's visual surface remains bounded, and the task-wide
lifecycle detail moves inside the existing last chronological tool row.
No transcript output or image previews are discarded. The screenshot does
not establish the installed build or full trace; physical retest is pending.


### Повторная визуальная проверка UI 484 (23.12.2026)

На Windows после обновления пользователь сообщил, что до первого вызова инструмента
видны два блока прогресса; при появлении действий один пропадает. Снимки активной и
завершённой задачи подтверждают, что после вызовов остаётся одна строка «5 действий»
и исчез широкий фон за композером. Обычный текст ответа по-прежнему окружён рамкой:
правило `workspace-theme.css` ошибочно приравнивало ответы к декоративным карточкам.
При открытии сводки, рабочей панели и контекста одновременно сводка перекрывала
список проектов, чат сжимался, карта контекста не была видна. Значения сводки (оценка
контекста) отличались от инспектора (фактический объём по провайдеру).

В UI 485 устранено наложение оптимистичного и сохранённого сообщения одного taskId
даже в переходном состоянии без clientMessageId; начальное раскрытие и индикатор
формирования ответа взаимоисключающие, а после появления текста или действий
лента владеет отображением прогресса. Обычные ответы не имеют внешней рамки или
подложки, оформление ошибок и пользовательских сообщений сохранено. Один выбранный
дополнительный раздел (сводка, рабочая панель, браузер, контекст) занимает правую область;
сводка больше не позиционируется за пределами чата. Рабочая панель не повторяет верхнюю
сводку метрик, использует локализованные компактные вкладки и понятные подписи задач.
Контейнер инспектора не сжимает дочерние секции: карта с абсолютными плитками имеет
гарантированную высоту, график ограничивает ширину столбцов и прокручивается по горизонтали
при длинной истории. Сохранены сырые данные и оба формата выгрузки. Методику подсчёта
токенов эти визуальные изменения не меняют. [CI UI 51337456907](https://github.com/rkfsociety/EvoHime/actions/runs/51337456907): 1154 теста прошли, 10 пропущено (TaskTimeline 28, layout contract 24); публикация UI 485 подтверждена. Повтор на устройстве ещё не подтверждён.


### Единый источник статистики диалога (UI 486)

Снимок UI 484 показал 9% в сводке и 6% в инспекторе; сводка также
выводила 0 входящих/исходящих токенов несмотря на фактически выполненные
запросы. Причина в двух независимых представлениях: `buildChatSummary`
суммировал только старые `model.usage` и показывал оценку `model.context`,
тогда как инспектор сопоставлял `model_trace`/ответы провайдера с запросами.
Индикатор шапки отдельно читал лишь runtime-события.

Существующий ограниченный сбор истории инспектора вынесен в общий
`useContextTelemetry`: App передаёт одну scoped-проекцию индикатору,
инспектору, сводке и рабочей панели; история не сбрасывается при переключении
панелей. Запрос истории — это локальное чтение Core, не запрос к модели.
Не загружаются данные чужого чата; проверка выбранной модели и совпадения
итераций остаётся в `buildContextAnalytics`. Известный ноль отличается от
неизвестного значения: сумма наблюдавшихся входных/выходных токенов
независимо nullable и помечена расходом по доступным ответам модели, а не
полным биллингом. Для накопленного расхода выбран один источник на каждую
задачу (durable usage либо runtime fallback), без сложения копий; оценка
старой задачи не скрывает фактический ответ новой. Сводка и рабочая панель
показывают один процент заполнения и маркировку факта/оценки. Число задач
не называется числом агентов. Добавлены тесты оценки 9% против факта 6%,
неизвестных значений и истинного нуля, изоляции и недублирования. CI и
визуальный повтор UI 486 ожидаются.


### Desktop model catalogue and context side-panel refinements

Hover or keyboard focus on an existing model option opens a compact non-interactive tooltip using the Core catalogue descriptor already received for that route. Text, image input, tool calls, reasoning and any other returned capabilities are distinguished as supported, unsupported or unknown. Unknown provenance is treated as unknown; missing context/output limits are dashes. No model-name heuristics, separate provider lookup or paid test is performed. Accessible option descriptions expose the same facts. RU/EN labels are translated. Android touch layout is unchanged in this desktop hover pass.

The composer uses the measured editor container, rather than the whole desktop viewport, to compact model/route/effort/security controls when a side panel occupies screen width. Existing buttons and native selections retain titles and accessible names; the settings row may wrap only at genuinely narrow widths. Context category table headings display a dash until any category in the section is known, instead of implying a measured zero. Real 1920×1032 side-panel sizing remains to be verified after CI and installation.

**Фактическая приёмка UI 486:** [CI 51339284826](https://github.com/rkfsociety/EvoHime/actions/runs/51339284826): 1156 тестов прошли, 10 пропущено; context-analytics — 12, chat-summary — 5, все блокирующие проверки зелёные. В живом прогоне на ПК при старте и работе показан один блок хода выполнения; treemap видна; итоговое заполнение контекста 5% (25.9k из 480k), суммы таблиц сессии 19.6k и настроек 6.29k. Обычный ответ без рамки. Открытый контекст увеличил высоту композера на 46 px — основание текущего адаптивного исправления, ещё не принято на устройстве. Сводку отдельно не открывали.

**CI UI 487 (23 декабря):** [модуль 51345388961](https://github.com/rkfsociety/EvoHime/actions/runs/51345388961) успешен, опубликован UI 487. 1160 тестов прошли, 10 пропущено; model-picker — 27, context-analytics — 13, layout-responsive — 25. Core 887 и Android 175 затем опубликованы, совместимый манифест зелёный. Реальная приёмка 1920×1032, совпадение сводки и инспектора и Android touch — отдельные проверки, не результаты CI.


### Выпадающий каталог моделей (23.12.2026)

Живой снимок UI 487: при открытии списка на стартовом экране виден текст
под полупрозрачным меню, появляется полоса прокрутки и меняется положение
композера; подсказка возможностей частично перекрывает избранное. Подсветка
кнопки модели в компактной строке не занимает всю ширину её группы.

Причина в коде: меню было абсолютным внутри прокручиваемого workspace,
автофокус мог прокрутить родителя, цвет смешивался с прозрачным фоном, а
подсказка привязывалась к кнопке строки, а не внешней границе каталога.
UI 489 переносит каталог в фиксированный portal с непрозрачным цветом темы,
ограничивает его доступным пространством окна, фокусирует поиск без прокрутки
и изолирует прокрутку списка. Подсказка располагается вне границ всего меню
с учётом свободного места; кнопка занимает всю компактную группу. Поиск,
выбор, избранное и Escape сохранены. Метаданные моделей не выдумываются.
Первый вариант UI 488 не прошёл CI: список в настройках Улья оказался вне
модального диалога. UI 489 сохраняет локальный каталог в диалогах и добавляет
проверку его доступности. Добавлены регрессии позиции, фокуса, прокрутки и CSS.
Повтор на установленном UI 489 требуется отдельно после публикации.


### Единый журнал рядом с Евой (23.12.2026)

Живой Android 177 подтвердил чистую переписку и рабочее облачко, но
пользователь отклонил отдельный модальный диалог журнала. По согласованному
направлению Android 179 и UI 490 показывают подробности действий прямо
в интерфейсе, без затемнения и блокировки композера.

Windows: stage Евы расположен над композером, поле ввода занимает всю
доступную ширину. Существующие transcript activity и lifecycle подробности
проецируются в один раскрываемый журнал у персонажа, независимо от количества
групп инструментов. Журнал ограничен по высоте и прокручивается внутри,
содержимое раскрывается над Евой. События привязаны к текущему чату и taskId;
при выборе прежнего задания доступен возврат к текущему. Доступные
рассуждения, итоговые ответы, интерактивные подтверждения и сообщения
пользователя остаются в диалоге; остановка работает независимо от раскрытия.
Нет второго события/источника телеметрии или отдельного окна.

Уточнение Windows по живому UI 568 (29.12.2026): во время работы обычного
чата лента не выводит отдельный блок публичного хода работы; остаётся только
компактный журнал у Евы. После подтверждённого окончания задача получает
максимум один исходно свёрнутый блок уже записанных публичных сообщений
перед итогом (при отсутствии отдельного итогового текста — в конце задачи).
Промежуточное ожидание CI не создаёт этот блок, а итоговый ответ анимируется
только при живом поступлении, включая legacy-повтор текста из дельт. Сохранены
подтверждения, ошибки, события, экспорт и история действий. Повтор на
установленной версии требуется после CI.

Android: сохранён ChatActivityPanel, раскрывается в ограниченном по высоте
немодальном блоке над Евой. Закрывается повторным тапом, крестиком или Back.
История задачи доступна из меню готового ответа. При переходе между чатами
и начале следующего задания раскрытие сбрасывается, сохраняя события и экспорт.
Добавлены регрессии области раскрытия, состава переписки, высоты, положения
Евы и доступа к остановке. CI и отдельные живые проверки необходимы.

Android 179: живой снимок подтвердил раскрытие журнала над Евой без модального окна. Пользователь заметил техническую строку метрик в финальном ответе. Core 889 / Android 180 отключают её добавление для foreground-чата: структурированные события usage, диагностические счётчики, сохранённый журнал и экспорт не изменены. Уже сохранённый текст старых ответов не переписывается. EN: inline journal visually confirmed; new Android foreground answers omit the generated metrics footer while retaining structured telemetry and export. Stored historical answers remain unchanged; retest after publication.

### Остатки LiteRouter рядом с композером / LiteRouter chat quota strip

Windows UI: для текущего маршрута LiteRouter отображаются подтверждённые остатки бесплатных окон аккаунта и выбранной модели (или дневные кредиты платного тарифа), время сброса при наличии; нет данных и устаревшие снимки отмечаются явно. Ключ и непрозрачная ревизия credentials должны совпасть; история чужого ключа и Улья не используется. Во время активной задачи опрашивается только существующий кеш Core раз в 15 с, без HTTP и запросов модели, поэтому при отсутствии новых наблюдений цифры могут не меняться. В простое видимый чат обновляет официальный read-only снимок раз в минуту. Данные не превращаются в лимиты провайдера при отсутствии подтверждения; реальные значения и доступность API проверяются отдельным живым тестом. EN: route- and key-revision-scoped quota strip; idle read-only account refresh, bounded cache-only reads during work, explicitly stale/unknown values, no model requests.

Android: рядом с выбором текущего маршрута LiteRouter отображаются последние подтверждённые общие квоты бесплатных запросов (1ч/4ч) или дневные кредиты платной модели; детали выбранной модели и время сброса доступны при нажатии. Снимок привязан к ключу, ревизии и запросу, при открытой клавиатуре полоса скрывается. Только существующий read-only account fetch с 60-секундным кешем; автообновление видимого чата вне активной задачи, во время работы отображается последний снимок, после 120 секунд или ошибки — явная отметка устаревания. Никаких запросов модели. EN: scoped cached quota snapshot near selected provider, model-specific details on tap, explicitly stale/unknown data; hidden with keyboard, no refresh during model execution and no model calls. Real device/provider replay still required.

CI correction (2026-12-23): Core 889 and Android 180 compilation failed because three escaped newline sequences were written literally in portable_read_coverage.rs. Fixed the syntax and formatted all five changed workspace Rust files (`rustfmt --check` succeeded; no local build/test). Replacement versions Core 890 / Android 181, CI and device replay pending. UI 491 and Shell 227 workflow tests passed independently; no source changes to those modules.

### Общий экран настроек Windows

Все разделы используют одну компактную колонку и единую геометрию панелей. Внешний вид, провайдер и модели, диагностика и безопасность больше не имеют разных случайных максимальных ширин. Состояние внешних агентов, активные задачи и уровень контроля видны без чтения служебных полей; JSON-формы, команды многоагентной проверки, языковых инструментов и стратегий промптов открываются в дополнительных блоках. В диагностике версии модулей показаны адаптивной сеткой, действия остаются доступны, технический отчёт раскрывается отдельно. Микрофон отделён от разрешений общего режима, которые выводятся компактным списком без повторяющегося пояснения. Все действия, доступность, темы и данные Core сохранены. Живая визуальная приёмка после публикации обязательна.

Компактные лимиты LiteRouter в композере обновляются через официальный read-only снимок Core раз в минуту в активном и бездействующем чате. Время восстановления остаётся в подсказке только при наличии подтверждённого значения; устаревшие остатки не выдаются за свежие. Развёрнутый журнал показывает состояние задачи и выполняющиеся инструменты над завершённой историей; повторное начало той же активной задачи не дублирует запись.

### Чат без проекта (Windows)

Группа «Без проекта» отображается даже при отсутствии чатов. Общая кнопка «Новый чат» и Ctrl+K сбрасывают выбранную папку в оболочке; плюс конкретного проекта создаёт пустой чат в этом проекте. Открытие отдельного чата также снимает выбор проекта. Список недавних проектов и их уровни доступа сохраняются. У отдельного чата собственный уровень доступа на время работы оболочки, по умолчанию с подтверждением. При отсутствии проекта операции, требующие рабочей папки (вложения и изолированное рабочее дерево), не наследуют предыдущий проект.


### Android: единое оформление окон (195)

Собственные диалоги приложения (создание, подтверждение публикации,
управление расписаниями и результаты Улья, лимиты и редактирование ключей
LiteRouter, выбор периода диагностических логов) используют существующие
`EvaDialogBuilder` / `EvaDialog`, а не стандартный серый AlertDialog.
Поля, выпадающие списки, радиокнопки и флажки используют общую палитру,
включая недоступные состояния. Длинное задание остаётся редактируемым в
прокручиваемом поле, действия доступны при небольшом экране. Подтверждение
публикации и удаление сохраняют исходные проверки и явное решение пользователя.
Системные запросы Android (доступ к микрофону, камере и уведомлениям,
выбор файлов, системное меню «Поделиться», установка APK, настройки ОС)
остаются под контролем Android; приложение не имитирует и не обходит их.
Статический регрессионный контракт не допускает возврата AlertDialog и
проверяет сохранение системных путей. Визуальная приёмка на смартфоне
после публикации остаётся отдельной проверкой.


### Android: отдельная модель Улья и данные аккаунтов (197)

Новое расписание предлагает список подключённых провайдеров и точные
ID моделей из общего gateway catalog. Начальное значение — текущий
чат, если его провайдер подключён; выбор сохраняется только в
definition расписания. При смене провайдера прежний каталог исключён,
ответы поздних запросов не меняют другой выбор, отсутствующая модель
не подменяется первым (возможно платным) вариантом. Доступность
бесплатной модели берётся из существующей маркировки каталога; это не
новая гарантия биллинга. Условия публикации, разрешения GitHub и
фонового запуска сохранены. Уже созданные расписания не меняются.

Настройки провайдера больше не показывают общий process-local
`provider_limits` как баланс выбранного ключа. LiteRouter использует
официальный баланс; пустой срок восстановления не отображается.
Rout.my показывает официальный кабинет; DeepSeek — подтверждённый
баланс по валютам, UnoRouter — квоту конкретного API-ключа, не
баланс аккаунта. Поддерживаемые снимки обновляются GET без вызова
модели, проходят bounded redacted Rust gateway projection, не
переносятся между провайдерами или после замены ключа. Недоступные
данные не превращаются в нулевой баланс. Системные лимиты остаются
в runtime, диагностике и явно помеченной наблюдаемой статистике
Улья, не подменяют показания аккаунта.

Кнопка «Стоп» использует центрированный 18dp графический знак вместо
символа шрифта, отдельное спокойное оформление и disabled state,
сохраняя область нажатия и поведение текущей задачи. Визуальная
приёмка на Android 197 ожидается; окно Android 195 визуально
подтверждено скриншотом пользователя.

### Android: названия и режим работы чата

Название пустого чата создаётся локально из первого отправленного текста
при принятии его в очередь, до ответа модели. При восстановлении истории
или очереди можно заполнить ещё пустое название; ручное имя не заменяется,
команда /continue названием не становится, дополнительных запросов к
провайдеру нет.

Режим работы явно сохраняется для каждого чата и текущей привязки проекта,
репозитория, ветки и сессии аккаунта. Возврат в тот же чат и перезапуск
приложения восстанавливают режим; новая привязка требует нового разрешения.
Смена проекта, отключение GitHub и отзыв доступа инвалидируют соответствующие
разрешения. Восстановленная очередь и сохранённые планы по-прежнему требуют
подтверждения, доступ к другим репозиториям не расширяется.

EN: a local initial title is set on queue admission, without waiting for a
model reply or making a title request. The explicitly selected work mode is
persisted for the exact chat/project/repository/branch/account session;
reopening the same chat preserves it. A changed binding requires a new
authorization and recovered work still requires review. Physical device
acceptance remains pending.

### Windows: отказ диагностического канала вывода (Shell Host 230)

Живой снимок 24.12.2026: Electron main сообщил EPIPE при записи
console.warn из внутреннего журнала safeStorage.encryptString. Это
не доказательство повреждения ключей. Защита установлена только для
stdout/stderr и диагностических методов console до запуска рабочих
обработчиков, запись редактированных событий JSONL не зависит от
закрытого канала. EPIPE регистрируется однократно; несвязанные ошибки
не подавляются, операции шифрования и IPC не изменяются.

EN: diagnostic stdout/stderr broken pipe handling is scoped to the
standard streams, with one redacted JSONL diagnostic. Other errors and
actual encryption failures retain their original semantics. CI and
physical Windows replay pending.

### Android: просмотр и управление неактивными чатами (201)

Список чатов остаётся доступным во время работы Евы. Другие неактивные
чаты можно переименовать, архивировать или удалить после явного
подтверждения. Просмотр их последних сообщений выполняется внутри
основной страницы без изменения выбранной активной сессии, её черновика,
режима доступа, очереди, журналов или обработчиков прогресса. При этом
история доступна только для чтения; отправка второго параллельного
запроса пока не поддерживается.

JNI использует отдельную блокировку по ID чата на весь период приёма,
выполнения и сохранения результата, чтения истории, удаления, записи
GitHub-публикации и отмены. Глобальная блокировка выполнения модели и
блокировка публикации сохранены. Нативная операция удаления проверяет
workspace и конкретный ID, а UI не разрешает удалить активный, ожидающий,
проверяемый или уже удаляемый чат. Проверка на реальном Android ожидается.

EN: while a conversation is running, inactive chats can be renamed,
archived, deleted after confirmation, or read in an inline history preview.
The active selection, draft, permissions, FIFO and callbacks remain intact.
Native history/deletion/publication operations share a conversation-scoped
lease, while model execution and GitHub publication stay serialized.
Parallel chat execution remains a separate requirement. Device acceptance
is pending.

### Android: независимые выполняющиеся чаты (202)

Сохраняется единая поверхность чата с переключением привязанной к ID
локальной проекции: очередь, отображённые сообщения, журнал, черновик,
состояние остановки и карточка GitHub принадлежат конкретному чату, а не
текущему экрану. Три независимых foreground-слота позволяют отправлять запрос
в другой чат до окончания предыдущего. Четвёртый и следующие чаты ждут
слот; внутри каждого чата порядок FIFO, ошибка или запрос подтверждения
приостанавливают только свою очередь. Проекция неактивного чата остаётся
в памяти во время работы и обновляется его собственными callback-ами.
Провайдер, модель и уровень размышления сохраняются отдельно по чату.
Ключи по-прежнему управляются в общих настройках; изменение ключа используемого
провайдера откладывается до завершения его очередей.

JNI допускает до четырёх модельных вызовов (три чат-слота и резерв для
голосового помощника), сохраняя блокировку по ID чата. Отмена адресуется
точным chat_id/turn_id. Ограничения провайдера по-прежнему применяет общий
gateway; три активные задачи не означают три одновременных HTTP-запроса.
GitHub preview/publish/CI используют существующую последовательную
блокировку публикации и проверку исходного SHA. Полный доступ проверяется
для исходного чата, аккаунта, репозитория и ветки, а не выбранного экрана.
Отзыв разрешения сбрасывает сохранённые и живые grants.

Состояние foreground_working Улья отражает все активные проекты, в том числе
несколько чатов одного проекта; завершение одного не сбрасывает оставшиеся.
Фоновая служба сохраняет существующие ограничения Android и не запускает
неподтверждённые операции после уничтожения процесса. Принятые запросы и
неотправленная очередь восстанавливаются существующим журналом и черновиками.
Реальная приёмка нескольких чатов, смены экрана, ожидания лимитов и Улья
на Android требуется после публикации.

EN: three independent foreground chat slots; each conversation keeps its
own FIFO, provider/model/effort, work mode, cancellation and activity journal.
Further conversations wait for a free slot. Switching the visible chat
does not redirect callbacks. Provider pacing remains shared and GitHub
publication serialized with the original binding and grant checked.
Hive foreground occupancy is counted by project, with multiple owners.
Existing durable recovery and Android service constraints are unchanged.
Device acceptance pending.


### Стабильная компоновка Улья и контекст диалога

В текущем кандидате UI правая панель Улья шире на больших экранах, все четыре
вкладки используют одинаковую геометрию шапки цели, области активных агентов,
строки лимита и футера карты. Смена содержимого правой панели и ожидание RPM
не должны пересчитывать размер Canvas или fit/zoom; узкие окна используют
адаптивное расположение и локальный скролл. Проверка предусмотрена в
визуальном CI на 1920×1032 и 900×720, включая смену вкладок и ожидание лимита.
Контекст принадлежит выбранному чату; в нечатовом экране Улья он не
показывается и не запрашивает телеметрию. Обычная и Hive-навигация не
запускают агентов и не меняют разрешения проекта. Живая приёмка ожидается.
