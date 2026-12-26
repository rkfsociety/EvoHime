# 219.4. Визуальная, производительная и пользовательская приёмка

Blocking: принятые [219.1](219-1-hive-cinematic-cosmos.md),
[219.2](219-2-hive-cinematic-cosmos.md), [219.3](219-3-hive-cinematic-cosmos.md).
Optional: завершённые соседние UX поставки 213/218.
Живой сценарий допускается только после исправленного runtime
и подтверждённой CI-поставки; синтетический стенд сам по себе
не доказывает автономную работу.

## Приёмка качества

1. В той же CI fixture matrix получить baseline и candidate wide
   1440×900, compact 900×720, high-DPI/ultrawide и zoom/selected;
   реальные размеры подтверждены в PNG. Сохранить не только
   одиночные кадры, но 10–20 секунд GIF или короткое видео/
   последовательность кадров в одинаковых фазах для 5/16 агентов,
   240 модулей, с движением камеры и пересечениями. Артефакты
   помечены «синтетический стенд», без имитации живой работы.
2. Сравнить глазами с художественным направлением: видны объём
   и фактура фотосферы, светотень и разные материалы планет,
   грязный шум/пересвет отсутствуют, тёмная глубина туманности,
   плавная форма и короткий след кораблей, чистые орбиты,
   читаемые подписи в обзоре и zoom. Не требовать копирования
   пикселей концепта, не называть AAA-качество измеренным фактом.
   Если эффект выглядит хуже — заменить/убрать его и повторить
   приёмку, не ограничиваться прохождением unit tests.
3. Сравнить JSON/CSV baseline и candidate с одинаковым runner,
   DPI, seed, сценарием и прогревом (219.1): frame intervals
   p50/p95/p99, draw duration p95, frame/sample count, dropped/
   long tasks, cold init/resize, CPU time и actual peak memory
   при наличии, unique surface bytes estimate и cache counters.
   Порог ≤10% деградации по сопоставимым метрикам, 60 FPS
   цель обычной сцены на подходящем стенде, полные измерения
   в отчёте; unknown отдельно. Нет fabricated FPS/CPU/memory.
   При деградации настроить bounded quality/LOD/cache или
   откатить дорогой эффект; не скрывать реальные данные для
   получения красивой цифры.
4. Регрессии: существующий scheduler, hidden/paused/
   reduced-motion, resize/theme/DPR, multi-city, реальные
   dispatch/arrivals, routing collision checks, label stability,
   overlay/pan/zoom/hit-test/keyboard equivalent, full names,
   RU/EN, light/dark, blank/partial/stale. Проверить, что
   анимация не меняет ни одного IPC runtime события, permissions
   или task state, не делает новых сетевых запросов, завершение
   видимого эффекта не подтверждает backend работу.
5. Если Android изменён — отдельный Android CI, compact и
   touch/zoom/reduce-motion, отсутствие постоянного фонового
   графического таймера и тяжёлых allocations. При доступном
   устройстве снять реальные показатели времени кадра и
   памяти штатными диагностическими средствами; не нагружать
   устройство/игру и не утверждать непроверенное.
6. После принятой CI-поставки живой Windows запуск пользователя:
   обновить штатным updater, подтвердить actual module versions/
   manifest, реальную карту выбранного проекта и действительное
   idle/active состояние, при разрешении пользователя снять
   wide и zoom/GIF без приватных путей/чатов. Сравнение с
   концептом субъективно, финальное слово за пользователем.
   Если runtime опять блокируется, оставить графическую
   приёмку fixture-only и отнести дефект к своему owner.

## CI, документация и откат

`.github/workflows/ui-bundle.yml`: существующий typecheck,
Vitest shards, Studio capture и performance gate; добавить
измерительные artifacts в этот механизм, не параллельный CI
универсального renderer. Сборка и тесты только CI согласно
AGENTS.md. Bump `release-versions/ui-bundle.txt` и `release-notes/ui-bundle.md` только при изменении публикуемого UI, Android
versionCode/versionName и его notes при исходниках Android.
Не bump docs/tests/CI-only, не менять Core из-за косметики.
Проверить exact head/push, зелёные требуемые jobs, artifact
и совместимость manifest, не публиковать реальные raw traces/
пути/личные сведения. Обновить RU/EN публичную историю развития,
`architecture/hive.md`, `current-state.md`, `release-evidence.md`
по фактическим результатам и ссылкам, не обещать ещё не проверенную
приёмку. Закрыть 219 по правилу каталога: перенести контракт,
evidence и удалить временные план-файлы только после завершения.

Откат — вернуть предыдущий совместимый UI material/geometry
projection, без изменения Core, SQLite, задач, модели, проекта,
настроек анимации или разрешений. Если ошибка только в
измерительном fixture, исправить fixture и повторить, не
приписывать production дефект без evidence.
