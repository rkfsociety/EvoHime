# Android 179: повтор GLM read-only и журнал (2026-12-23)

## RU

Источники: обезличенная сводка экспорта Android 0.0.179 и хронология одного завершённого прогона; живые снимки закрытого и открытого журнала и финального ответа. Модель glm-5.3-flash:free, LiteRouter, максимальный уровень рассуждений; повтор сценария Android 175. Встроенный маркер Core и версия репозитория в отчёте Евы — 0.0.000888. Указание маркера основано на ответе и известной сборке, сырые тела инструментов в экспорте отсутствуют.

| Показатель | Android 175 | Android 179 |
| --- | ---: | ---: |
| Запросы | 6 | 4 |
| Вызовы | 10 | 7 |
| Входные токены | 82577 | 23906 |
| Выходные токены | 1772 | 4123 |
| Всего | 84349 | 28029 |
| Из кеша (отчёты) | 34048 (6/6) | 4864 (1/4) |
| Время, с | 68.98 | 104.707 |

Все семь вызовов успешны, AGENTS.md прочитан диапазонами 0–4000–8000–8877 на одном SHA. Два параллельных чтения по два вызова. Нет вызовов записи или обнаруженных циклов; отчёт различает встроенную сборку, удалённый репозиторий и недоступную локальную папку. Четыре подтверждённых ответа модели заняли суммарно 94.703 с. Расход в этом повторе снизился примерно на 67%, время выросло; это наблюдение одного прогона, не гарантия качества/оплаты. Кеш неполный, сравнение кеша напрямую невозможно. Оценка последнего контекста 18063 и provider input 8092 — разные измерения, не подтверждение ошибки биллинга. Каталог инструментов 4928 расчётных токенов. Следующие кандидаты: адаптивный размер чтения, известные пути и независимое чтение без лишних запросов.

Снимки подтвердили раскрытие журнала над персонажем без отдельного окна и затемнения. Выявлена строка «Метрики Core» в ответе: её дописывал общий portable loop после формирования результата. Core 889 / Android 180 отключают только текстовый footer для foreground-чата, сохраняя события usage, диагностику и экспорт. Добавлена регрессия чистого ответа с проверенными счётчиками. Старые сохранённые ответы не меняются. Тест новой сборки и проверка Windows UI 490 на устройстве остаются открыты. Источники предыдущего прогона: [Android 175](audit-android-175-2026-12-23.md). Не подтверждает автономность Улья на 8/24 часа.

## EN

A live Android 179 GLM read-only replay on LiteRouter (maximum reasoning) completed: 4 model requests, 7 successful tools, 28029 tokens (23906 input, 4123 output), 4864 cached on 1/4 reports, 104.707 s. AGENTS.md fully read on one revision; runtime build marker 888 is reported separately from repository version. No raw tool response bodies available; no local workspace access claimed. Compared with Android 175: observed tokens −67%, elapsed time +52%, not a controlled billing or quality guarantee. Provider latency 94.703 s; cache coverage differs. Core context estimate 18063 and actual provider input 8092 are distinct. Adaptive small-file reads, direct known paths and parallel independent reads are candidates, not implemented here.

Screenshots confirm inline journal disclosure without a modal, and identify an unwanted appended metrics footer in the final answer. Core 889 / Android 180 opt out of that textual footer for foreground chat while preserving numeric diagnostics, persisted usage, journal, and export. Regression checks exact answer and retained counters. Previously stored text is not rewritten. Device replay and Windows UI 490 acceptance remain open. No 8/24h Hive acceptance claim.

### Следующая реализация / next implementation

Core 889 и Android 180: удалённое чтение запрашивает до 12000 символов по умолчанию, ограничивая JSON-encoded text 24 KiB и сохраняя Unicode offsets, точный next_offset и проверку SHA. Старые явные диапазоны работают; staged text остаётся 4000 символов. Существующий turn-local coverage использует те же пределы и не отдаёт слишком крупную реконструкцию. Независимые auth/repo/version/file calls могут выполняться существующим пакетным механизмом без добавления прав. Известные пути читаются напрямую; новый живой повтор нужен для оценки экономии.

Remote reads default to 12000 Unicode characters, with a 24 KiB escaped-text cap and revision-pinned continuation. Staged range stays at 4000. Existing coverage and read batches remain bounded; no extra rights. Actual post-change savings require device replay.

Адаптивный PortableLoadout использует существующий детерминированный Core selector. До восьми основных схем плюс tool_search только при наличии скрытых разрешённых инструментов; до восьми открытых схем, при исчерпании лимита вытесняются старые. Список скрытых ID не даёт прав, точный discovery открывает схему только со следующего запроса; scope, стратегия восстановления, приватный сетевой барьер и tool-free финал сохраняются. Discovery учитывается как вызов, но не как доказательство прогресса. EN: bounded turn-local loadout reuses Core lexical selection, exposes only current authorized schemas, reveals hidden tools in subsequent requests, and preserves existing scope, network and budget constraints.

CI correction (2026-12-23): Core 889 and Android 180 compilation failed because three escaped newline sequences were written literally in portable_read_coverage.rs. Fixed the syntax and formatted all five changed workspace Rust files (`rustfmt --check` succeeded; no local build/test). Replacement versions Core 890 / Android 181, CI and device replay pending. UI 491 and Shell 227 workflow tests passed independently; no source changes to those modules.
