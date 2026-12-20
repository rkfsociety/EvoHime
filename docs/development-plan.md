# План разработки EvoHime Desktop

Обновлено: 2026-12-21.

## Цель
Сохранять стабильный локальный Windows AI-agent: пользователь запускает один
desktop-клиент, выбирает workspace и модель, выполняет задачу и получает поток
событий через authenticated versioned named pipe. Core остаётся владельцем
состояния, прав, эффектов и SQLite; Electron отображает только IPC-проекцию.

Foundation, desktop shell, automation, self-repair/self-update и основные
технические release-gates уже реализованы. Пользовательский self-repair —
строго ручной: provider и model выбираются до запуска, diagnose/commit/push/
restart подтверждаются отдельно. Автоматический ремонт, автоматический push и
новые версионные релизы в текущий scope не входят.

## Источник текущего состояния
Исправления автономного выполнения и оставшиеся проверки на устройствах
отслеживаются в [аудите Евы](audit-eva-self-work.md). Практические замеры
выполняются после установки совместимого набора опубликованных модулей.

Факты о checkout находятся в [`current-state.md`](current-state.md).
Архитектурные контракты — в [`architecture.md`](architecture.md), security
границы — в [`../SECURITY.md`](../SECURITY.md), release evidence — в
[`release-evidence.md`](release-evidence.md). Каталог планов и точные зависимости
этапов — в [`plans/README.md`](plans/README.md).

## Исполняемая очередь
Порядок задают зависимости этапов каждого плана. У плана 203 есть дополнительный этап 203.5.
Текущий активный каталог содержит планы `185–188`, `193–195`, `203`, `205` и `208–211`;
планы `184` и `206–207` закрыты. Точные темы, статусы и зависимости находятся в
[`plans/README.md`](plans/README.md).
Планы 01–181, 183, 189–192, 196–202, 204 и 206–207 перенесены в канонические документы, а закрытые MVP-планы
`127–130` не входят в очередь повторно.

| Диапазон | Содержание | Статус |
| --- | --- | --- |
| 102 | Agent Git Change Sets v1: baseline, attribution, safe commit/undo | реализован 2026-09-09 |
| 118 | persistent agent organization registry | реализован 2026-09-04 |
| 120 | grounded research workspace | реализован 2026-09-09 |
| 121 | local model performance calibration | реализован 2026-09-09 |
| 122 | verification evidence ledger | реализован 2026-09-09 |
| 123 | content-aware context compression | реализован 2026-09-09 |
| 124 | project quality contract | реализован 2026-09-09 |
| 125 | free provider reliability routing | реализован 2026-09-09 |
| 126 | design intent review lane | реализован 2026-09-09 |
| 127–130 | remote control, local inference, model cascade, task leases | MVP-контуры реализованы 2026-09-09 |
| 131 | unified context namespace | реализован 2026-09-09 |
| 132 | durable background execution plane | реализован 2026-09-09 |
| 133 | built-in developer utilities | реализован 2026-09-09 |
| 134 | host resource telemetry & pressure guard | реализован 2026-09-09 |
| 135 | Core-owned Code Review Lane | реализован 2026-09-09 |
| 136 | evidence-preserving static analysis packs | реализован 2026-09-09 |
| 137 | agent context loadouts | реализован 2026-09-09 |
| 138 | skill source & update lifecycle | реализован 2026-09-09 |
| 139 | kernel capability facade | реализован 2026-09-09 |
| 140 | authorized security assessment lane | реализован 2026-09-09 |
| 144 | модульный manifest и выборочное обновление компонентов | реализовано 2026-09-04 |
| 149–167 | review, model compare, policy, suggestions, experiments, computer use, execution board, grounding, temporal memory, IDE, checkpoints, diagrams, compatibility, motion, recipes, voice output, command center | реализованы 2026-09-09 |
| 168 | Hardware Fit Evidence Catalog | закрыт 2026-09-14 |
| 169 | Agent Client Protocol Bridge | закрыт 2026-09-14 |
| 170 | Multi-Reviewer Ensemble & Adjudication | закрыт 2026-09-14 |
| 171 | Language Intelligence Runtime | закрыт 2026-09-15 |
| 172 | self-healing updater и recovery без нового модуля | закрыт 2026-09-15 |
| 173 | Cloud Provider Profiles | закрыт 2026-09-25 |
| 184 | Оценка трасс выполнения | закрыт 2026-12-18; CI и публикация подтверждены |
| 185 | Симуляция поведения агента | требуется оценка трасс из плана 184 |
| 186 | Локальные решения по заданной схеме | требуется проверенный локальный запуск модели и контроль ресурсов |
| 187 | Универсальное управление ПК Windows: API/CLI/UIA/visual GUI, cross-app workflows, проверенные навыки, text/free routes | для проверки поведения нужен план 185; расширение 195 опционально |
| 188 | Дерево исследовательских экспериментов | планы 184 и 185 опциональны для запуска экспериментов |
| 189 | GitHub Public Repository Integration v1 | закрыт; контракт перенесён в канонические документы |
| 193 | Agent Coordination, Loop Guards и Session Recall | повторное чтение возвращает ссылку на результат, но шаг модели расходуется |
| 194 | Background Jobs Control Center | active implementation contract |
| 195 | Capability Extensions и Workflow Composition | active implementation contract |
| 197 | Изолированные сессии чатов (провайдер, модель, права и worktree) | закрыт 2026-11-20; CI и module release gates пройдены |
| 198 | Независимые EvaPulse и Улей | закрыт 2026-11-21; CI, module releases и compatible manifest пройдены |
| 199 | Живой город-архипелаг реальной архитектуры Улья | закрыт 2026-11-27; CI и release evidence подтверждены |
| 200 | Сотовая архитектура Улья, конвейер Королевы и динамическая симуляция | закрыт 2026-11-27; CI и release evidence подтверждены |
| 201 | Полноценное разделение модулей `evohime-core` и `evohime-hive` | закрыт 2026-11-27; зависимость `evohime-core -> evohime-hive` удалена, CI пройден |
| 203 | Перенос исполнения из Core в сервисы | этап 203.5 закрыт, остаются переносы в волнах 3–4 и очистка зависимостей |
| 205 | Запланированные задачи | UI/Core lifecycle реализованы; CI и release evidence pending |
| 208 | Автоматическая калибровка лимитов | ручные лимиты Улья разделены по провайдерам и моделям, автоматическая калибровка ещё предстоит |
| 209 | Codex CLI для агентов Улья | запланированы отдельные сессии для каждого назначения |
| 210 | Eva Device Hub | план управления внешними устройствами с Android; реализация не начата |
| 211 | [EvoHime Local Intelligence](plans/211-0-evohime-local-intelligence.md) | 0 из 14 этапов принято. Аудит, локальные модели, гибридная маршрутизация и Hive |

Планы 01–173 закрыты и удалены из временного каталога после переноса
контрактов и evidence в канонические документы. Нельзя считать план закрытым
по одному stage-файлу или по наличию кода: закрытие требует реализации,
recovery, IPC/UI при наличии, focused tests, release evidence и обновления
канонической документации.

Подробности закрытых планов не дублируются здесь: их контракты находятся в
`architecture.md`, подтверждённое состояние — в `current-state.md`, а проверки
и release-gates — в `release-evidence.md`. Каталог `docs/plans/` содержит только
незавершённые планы.

## Правила реализации
- работать в текущей ветке `main`, не создавать новую ветку без прямого запроса;
- перед работой проверять sync, `.project`, проектные правила и чистоту дерева;
- не выносить runtime-состояние или бизнес-логику из Rust Core в renderer;
- любое изменение IPC обновлять на Rust и Electron сторонах с contract tests;
- новые Rust-функции и исправления покрывать тестами;
- сохранять sandbox, timeout, cancellation, approval и bounded resource limits;
- после изменений запускать быстрые релевантные checks и `git diff --check`;
- изменения коммитить task-only; push выполнять по правилам корневого `AGENTS.md`.

## Gate для каждого этапа
Перед переходом к следующему этапу должны быть подтверждены:
1. contract/schema и миграция совместимы с предыдущей версией;
2. runtime владеет состоянием, recovery и cancellation;
3. IPC projection typed и authenticated, UI не получает лишних полномочий;
4. focused tests и релевантные Rust/Electron/package checks зелёные;
5. release evidence redacted, ссылки исправны, `git diff --check` проходит;
6. канонические `current-state.md`, `architecture.md` и при необходимости
   `release-evidence.md` обновлены, а закрытые plan-файлы удалены.

## Команды проверки
Полный список команд находится в [`../AGENTS.md`](../AGENTS.md). Локально допустимы только статические проверки, включая `git diff --check`.
Сборки и тесты выполняются в GitHub Actions после разрешённого push.

## Открытые пункты
- Проверить на ПК и Android продолжение длинного поручения после сжатия и перезапуска. Автоматическая сверка локальных файлов ограничена существующими ревизиями с ожидаемым хешем. Неизвестные внешние эффекты требуют ручной сверки.
- Измерить фактический расход токенов и стоимость на длинном поручении. Стоимость LiteRouter доступна при успешном запросе учёта; отсутствие данных сохраняется как неизвестное значение.
- восстановление сжатого наблюдения из кеша попытки теперь показывается в трассе
  Android отдельно от пропуска повтора (`tool_restored`), с регрессионными
  тестами в Core и Java; текущая логика восстановления уже покрыта, осталось
  проверить на живом длинном чтении, что сжатие и восстановление чередуются
  без потери доказательств;
- добавить сквозную Electron-проверку секции бюджета Улья с подключённым Core;
  сейчас отдельные состояния секции покрыты UI-тестами, а снимок — Rust-тестами;
- план 208 фиксирует контракт: выученные per-model RPM/RPH/RP4H/RPD сохраняются
  между запусками Core; ожидающий rate-limit запрос остаётся только в памяти
  текущего процесса. Текущему gateway-лимитеру и durable dispatch-маркерам ещё
  предстоит быть сведёнными в один контракт;
- обновить календарь публичных праздников Китая после 2026 года: для других лет
  стоимость DeepSeek намеренно показывается как недоступная;
- при необходимости суммировать дневной расход DeepSeek при смене профиля в
  течение суток: сейчас выборка ограничена провайдером и моделью текущего
  маршрута.
