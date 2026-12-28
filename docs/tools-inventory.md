# EvoHime — все инструменты агента (tools / function calls)

> Проект: **EvoHime** — локальный Windows AI-agent (Electron-оболочка + Rust Core + SQLite + supervisor).
> Дата сверки: 2026-12-10. Источник истины: `crates/tool-runtime`.
> Реестр: `ToolRegistry::bootstrap()` в `crates/tool-runtime/src/registry.rs`.
> Встроенных инструментов: **108** (102 active + 6 retired; `BUILTIN_TOOL_COUNT`, `crates/tool-runtime/src/registry.rs`).
>
> Номера строк в цитатах зафиксированы на дату сверки и могут сдвигаться после правок; ориентируйтесь на имена функций и путей.

`git_fetch` принимает `remote` и `branch`, проверяет настроенный remote и
обновляет соответствующий remote-tracking ref без изменения HEAD и файлов.
Реализация находится в `crates/tool-runtime/src/tools/git.rs`. Остальная часть
справочника ниже отражает предыдущую сверку.

`browser_session` — единственный новый typed Core gateway для встроенного
браузера Windows; требуется BrowserAccess. Доступны status/create/navigate/
snapshot/click/fill/select/scroll/back/forward/reload/close. Сессия привязана к
доверенному чату, изменения требуют актуальной revision и refs. Старые шесть
raw CDP имён остаются retired. / No arbitrary selectors, credentials, native
desktop input, or upload/download. The historical table below predates these
additions.

`bash` принимает `program` с необязательным `args` либо `command`, но не
интерпретатор или путь к executable. Ошибки отсутствующей команды и запрещённого
прямого запуска интерпретатора имеют раздельные коды `bash_invocation_required`
и `bash_direct_program_required`; модель получает точную подсказку вместо повторной
полной схемы. Только существующий разрешённый скрипт может исполняться через
`run_script` с обычным `ScriptExecute` и правилами проекта. Ни один код ошибки
не разрешает обход, inline-код, автоматическое исполнение или новый script-wrapper.
EN: Missing invocation and forbidden direct executable now have separate recovery
codes; existing authorized scripts use `run_script` under the original policy.

## 0.1 Что именно описано

Инструмент (tool / function call) — функция, которую модель вызывает через Core. Каждый инструмент:

- зарегистрирован в `ToolRegistry` как `ToolDefinition` (`crates/tool-runtime/src/registry.rs`);
- имеет манифест `tool/manifest/v1` (`crates/tool-runtime/src/manifest.rs`);
- исполняется адаптером из `crates/tool-runtime/src/tools/*.rs` (либо `developer_utilities.rs`);
- проходит проверку прав, approval, таймаут и sandbox в `ToolRegistry::execute_with_cancellation`.

Что **не** входит в этот справочник:

- IPC-команды Electron (`workspace.*`, `chat.*`, `provider.*`, `identity.get`, `repository.get`) — это локальное состояние оболочки, а не модельные tools; их обслуживает main-процесс (`crates/desktop-ipc/proto/evohime.desktop.proto`);
- инструменты удалённых MCP-серверов — они динамические и вызываются только через `mcp_call` / `mcp_discover`;
- сервисные контракты `evohime-hive`, listener, updater, ambient — у них отдельные протоколы, не `ToolRegistry`.

Отдельно: `browser_session_navigate/read/click/screenshot/type/close` — «retired»-инструменты. Они зарегистрированы только ради диагностики и сохранённых диалогов, всегда завершаются `legacy_disabled` и исключены из каталога модели (`crates/evohime-core/src/adaptive_tool_catalog.rs`). Итого 99 активных и 6 retired-id.

> Продуктовая поддержка ОС: Windows — desktop-оболочка, Linux — только headless Core CLI (`eva doctor` / `eva run`), macOS не поддерживается. Упоминания «Windows/Linux/macOS», «Windows/macOS/Linux» и «любая» в разделах ниже описывают платформонезависимость Rust-кода, а не подтверждённую работу продукта на macOS. Фактическая доступность каждого инструмента в текущем окружении вычисляется по манифесту (`platforms`, `platform_backend`, `external_dependencies`, `headless_support`) и показывается в Doctor.

## 0.2 Как читать таблицу

| Колонка | Значение |
|---|---|
| **Имя** | канонический `tool_id`; историческое написание через точку (`git.status`) резолвится в underscore-форму (`resolve_tool_id`) |
| **Что делает** | назначение по описанию инструмента и коду |
| **Вход** | поля JSON-схемы; `?` — необязательное |
| **Выход** | `ToolResult { output: String, structured: Value }` в человекочитаемом виде |
| **Как исполняется** | `file I/O`, `shell/process`, `HTTP`, `git process`, `pure` (локальный расчёт), `SQLite`, `internal Core`, `MCP` |
| **ОС** | где реально работает код; «Windows/Linux/macOS» — платформонезависимый Rust; особенности отмечены в подразделах |

Общие правила для всех 105 инструментов:

- внешний таймаут — `tokio::time::timeout(definition.timeout, ...)` в `registry.rs:1268-1274`, плюс собственный `TIMEOUT` каждого инструмента;
- отмена — `CancellationToken` (там же, `select!`);
- sandbox путей — `WorkspaceSandbox` (`crates/tool-runtime/src/sandbox.rs`), если инструмент вообще трогает файлы;
- сеть — только через `assert_safe_http_url` и allow-list (`crates/tool-runtime/src/ssrf.rs`);
- `dry_run: true` поддерживают 15 мутирующих инструментов (`DRY_RUN_TOOLS`, `registry.rs:273-289`).

## 0.3 Сводная таблица (105 инструментов)

| Имя | Что делает | Вход | Выход | Как исполняется | ОС |
|---|---|---|---|---|---|
| `read` | Читает UTF-8 файл workspace и отдаёт окно строк с хэшем и ревизией | вход: path, offset?, limit? | выход: пронумерованные строки + bytes, content_hash, revision, namespace, start_line, end_line, total_lines, truncated | file I/O | Windows/Linux/macOS |
| `read_many` | Читает до 16 файлов за один вызов, делегируя каждый элемент инструменту `read` | вход: files[{path, offset?, limit?}] | выход: results[] с path, range, content_hash, content, total_lines, truncated, error + общий truncated и max_response_bytes | file I/O | Windows/Linux/macOS |
| `file_delete` | Удаляет файл (с проверкой expected_hash) или каталог (только с recursive=true) | вход: path, recursive?, expected_hash? | выход: path, type (file/directory), recursive?, change_set | file I/O | Windows/Linux/macOS |
| `file_move` | Перемещает/переименовывает файл или каталог внутри workspace | вход: from, to, expected_hash? | выход: from, to, change_set | file I/O | Windows/Linux/macOS |
| `file_copy` | Копирует файл (нужен expected_hash) или каталог рекурсивно (recursive=true, симлинки запрещены) | вход: from, to, recursive?, expected_hash? | выход: from, to, recursive, change_set | file I/O | Windows/Linux/macOS |
| `file_stat` | Отдаёт метаданные файла или каталога, для файла — SHA-256 | вход: path | выход: path, is_directory, is_file, size_bytes, modified_timestamp, permissions, hash | file I/O | Windows/Linux/macOS (permissions только на unix) |
| `mkdir` | Создаёт каталог со всеми родителями внутри workspace | вход: path | выход: path | file I/O | Windows/Linux/macOS |
| `write` | Записывает полный UTF-8 текст файла; перезапись требует expected_hash | вход: path, content, expected_hash? | выход: path, bytes, change (created/updated), content_hash, new_hash, revision, namespace, change_set | file I/O | Windows/Linux/macOS |
| `edit` | Применяет unified diff или точную замену old_text→new_text к одному файлу | вход: path, patch?, old_text?, new_text?, expected_hash (обязателен) | выход: path, hunks_applied, bytes, content_hash, new_hash, revision, namespace, change_set | file I/O | Windows/Linux/macOS (CRLF сохраняется) |
| `glob` | Ищет файлы workspace по одной или нескольким glob-маскам (`**/*.rs`) | вход: path?, pattern (строка или массив), limit? | выход: относительные пути, `entries`, `details` (type, size), `truncated`, `matches` | file I/O | Windows/Linux/macOS |
| `list_dir` | Перечисляет записи одного каталога workspace | вход: path?, limit? | выход: записи каталога (`dir/` с суффиксом), `entries`, `details`, `truncated` | file I/O | Windows/Linux/macOS |
| `grep` | Ищет текст или регулярное выражение в файлах workspace: ripgrep, при его отсутствии — встроенный обход | вход: query (строка или массив, alias `pattern`/`text`), path?, glob?, limit?, regex?, ignore_case? | выход: `matches` (path, line, text), `count`, `engine` | file I/O + shell (ripgrep) | Windows/Linux/macOS |
| `tool_search` | Лексический поиск по авторизованному каталогу инструментов | вход: query | выход: `query`, `results` (id, description, category) | pure | Windows/Linux/macOS |
| `tool_describe` | Показывает полную схему и описание одного авторизованного инструмента | вход: id | выход: id, description, category, schema, required_permissions, side_effect, approval | pure | Windows/Linux/macOS |
| `skill_load` | Загружает ограниченное тело доверенного workspace-skill по идентификатору | вход: skill_id | выход: текст skill + skill_id, version, content_hash, cache_hit, allowed_tools, truncated | file I/O | Windows/Linux/macOS |
| `sqlite_inspect` | Перечисляет таблицы и представления в SQLite-базе workspace без изменения файла | вход: path | выход: `action:"tables"`, `entries` (type, name, sql), `truncated` | SQLite | Windows/Linux/macOS |
| `sqlite_schema` | Показывает сохранённый DDL одной таблицы или представления | вход: path, table | выход: `action:"schema"`, `schema` (type, name, sql) | SQLite | Windows/Linux/macOS |
| `sqlite_query` | Выполняет один ограниченный read-only SELECT-запрос | вход: path, query, limit? | выход: `action:"query"`, `columns`, `rows`, `rows_returned`, `truncated`, `result_limit_bytes` | SQLite | Windows/Linux/macOS |
| `logs_tail` | Читает последние N строк лог-файла | вход: path, lines? | выход: хвост лога, `lines_shown`, `total_lines` | file I/O | Windows/Linux/macOS |
| `logs_grep` | Ищет литеральный шаблон в лог-файле или дереве каталогов | вход: pattern, path?, case_insensitive?, invert_match?, context_lines? (принимается и игнорируется) | выход: строки `N: текст`, `matches_count`, `truncated` | file I/O | Windows/Linux/macOS |
| `bash` | Запускает одну программу напрямую (program + args) внутри workspace, без командной оболочки; интерпретаторы и shell-бинарники запрещены политикой | вход: program/command, args?, cwd?, timeout_ms? | выход: stdout/stderr + exit code | прямое создание процесса (`tokio::process::Command`) под профилем `restricted-process-v1`; `command` лишь разбивается на слова, `cd X && ...` превращается в cwd | любая ОС (Windows/Unix), но `pwsh/cmd/sh/bash/python/node` и подобные отклоняются |
| `shell` | Выполняет строку командной строки через платформенный shell: PowerShell на Windows, `sh` на Unix (пайпы, переменные, циклы) | вход: command (≤ 64 KiB), cwd?, timeout_ms? | выход: stdout/stderr + exit code (+ имя shell и путь временного скрипта) | текст пишется во временный `.ps1`/`.sh` и запускается как «интерпретатор + файл», без вложенного shell; скрипт удаляется после запуска | Windows: `pwsh`, затем `powershell`; Unix: `sh` |
| `run_script` | Запускает уже существующий файл скрипта внутри workspace через интерпретатор из закрытого allow-list, без inline-кода | вход: interpreter, script, args?, cwd?, timeout_ms? | выход: stdout/stderr + exit code (+ interpreter и разрешённый путь) | `интерпретатор + флаги + путь к файлу`; inline-переключатели (`-c`, `-e`, `-Command` и т.п.) отклоняются; файл ≤ 1 MiB | Windows/Unix: `pwsh`\|`powershell`, `python`\|`python3`\|`py`, `node` |
| `git_status` | Короткий статус репозитория: ветка и изменения (`git status --short --branch`) | вход: `{}` — аргументы запрещены (`ensure_no_input`) | выход: `ToolResult { output: stdout, structured: {command, stdout, stderr, stdout_truncated, stderr_truncated, status_code} }` | git process (`git -C <workspace_root> status --short --branch`) | Windows/macOS/Linux; на Windows дочерний процесс в Job Object, `kill_on_drop` |
| `git_diff` | Незакоммиченный diff рабочего дерева/индекса, опционально по одному пути | вход: `{}` или `{"path": "<workspace-relative>"}`; лишние поля отклоняются (`deny_unknown_fields`) | выход: тот же `ToolResult` (stdout = текст diff) | git process (`git -C <workspace_root> diff --no-ext-diff --unified=3 [-- <path>]`) | Windows/macOS/Linux; Windows Job Object + `kill_on_drop` |
| `git_commit` | Создаёт коммит: либо только перечисленные пути (`add` + `commit --only`), либо уже проиндексированные изменения; добавляет трейлер Co-authored-by EvoHime | вход: `{"message": "<текст>"}` обязательно, `"paths": ["<workspace-relative>", ...]` опционально | выход: `ToolResult` от git, либо `{"status":"nothing_to_commit","ok":false}` с русским текстом | git process (`git -C <workspace_root> add -- <paths>` затем `commit -m <msg> --only -- <paths>` или `commit -m <msg>`), плюс вспомогательный `git status --porcelain=v1` | Windows/macOS/Linux; Windows Job Object + `kill_on_drop` |
| `git_pull` | Обновление из настроенного remote только fast-forward (`--ff-only`) | вход: `{}` или `{"remote": "...", "branch": "..."}` | выход: стандартный `ToolResult` git | git process (`git -C <workspace_root> pull --ff-only [remote] [branch]`) после проверки remote и его URL | Windows/macOS/Linux; Windows Job Object + `kill_on_drop` |
| `git_push` | Публикация коммитов в настроенный remote; force-варианты запрещены | вход: `{}` или `{"remote": "...", "branch": "...", "force": false}`; `force: true` отклоняется | выход: стандартный `ToolResult` git | git process (`git -C <workspace_root> push [remote] [branch]`) после проверки политики и remote | Windows/macOS/Linux; Windows Job Object + `kill_on_drop` |
| `git_log` | Ограниченная история репозитория или одного пути | вход: `{}` или `{"max_count": 1..=100, "path": "<workspace-relative>"}`; по умолчанию `max_count=20` | выход: `ToolResult` (stdout = `--format=fuller`, `--date=iso-strict`) | git process (`git -C <workspace_root> log --no-ext-diff --date=iso-strict --format=fuller -<N> [-- <path>]`) | Windows/macOS/Linux; Windows Job Object + `kill_on_drop` |
| `git_show` | Ограниченный показ коммита/объекта (diff, опционально `--stat`) | вход: `{}` или `{"reference": "<rev, по умолчанию HEAD>", "stat_only": true}` | выход: `ToolResult` (stdout = diff/статистика) | git process (`git -C <workspace_root> show --no-ext-diff --format=fuller [--stat] <reference>`) | Windows/macOS/Linux; Windows Job Object + `kill_on_drop` |
| `git_blame` | Авторство строк для файла в workspace, опционально диапазон до 500 строк | вход: `{"path": "<workspace-relative>"}` обязательно, `"start_line"`/`"end_line"` опционально (оба или ни одного) | выход: `ToolResult` (stdout = вывод `git blame`) | git process (`git -C <workspace_root> blame [-L <start>,<end>] -- <path>`) | Windows/macOS/Linux; Windows Job Object + `kill_on_drop` |
| `git_list_changed_files` | Список изменённых файлов со статусами (`git status --short`), включая все untracked | вход: `{}` — аргументы запрещены (`ensure_no_input_for`) | выход: `ToolResult` (stdout = строки `XY path`) | git process (`git -C <workspace_root> status --short --untracked-files=all`) | Windows/macOS/Linux; Windows Job Object + `kill_on_drop` |
| `git_branch_list` | Перечисляет локальные и удалённые ветки | вход: нет полей | выход: stdout `git branch -a` + `structured.branches` | git process (run_bounded_git) | Windows / macOS / Linux (git в PATH) |
| `git_branch_create` | Создаёт ветку от `HEAD` или от указанной базы | вход: name, from? | выход: текст `Branch '<name>' created` + `structured.branch` | git process (run_bounded_git) | Windows / macOS / Linux |
| `git_branch_switch` | Переключается на существующую ветку (`git switch`) | вход: name | выход: текст `Switched to branch '<name>'` + `structured.branch` | git process (run_bounded_git) | Windows / macOS / Linux (git ≥ 2.23) |
| `git_branch_delete` | Удаляет локальную ветку только с `-d` (safe delete) | вход: name | выход: текст `Branch '<name>' deleted` + `structured.branch` | git process (run_bounded_git) | Windows / macOS / Linux |
| `git_merge` | Вливает ветку в текущую (`--no-ff`, `-s <strategy>`) | вход: branch, strategy?, no_ff (bool, default false) | выход: stdout git merge + `structured.action=branch/success` | git process (run_bounded_git) | Windows / macOS / Linux |
| `git_reset` | Двигает `HEAD` в режиме soft/mixed/hard | вход: commit, mode (default `mixed`) | выход: stdout git reset + `structured.action/commit/mode` | git process (run_bounded_git) | Windows / macOS / Linux |
| `git_revert` | Создаёт коммит, отменяющий указанный | вход: commit, message? | выход: stdout git revert + `structured.action/commit` | git process (run_bounded_git) | Windows / macOS / Linux |
| `git_cherry_pick` | Применяет чужой коммит в текущую ветку | вход: commit | выход: stdout git cherry-pick + `structured.action/commit` | git process (run_bounded_git) | Windows / macOS / Linux |
| `git_rebase` | Перебазирует текущую ветку на `onto` (`-i` при interactive) | вход: onto, interactive (bool, default false) | выход: stdout git rebase + `structured.action/onto/interactive` | git process (run_bounded_git) | Windows / macOS / Linux |
| `git_tag_list` | Перечисляет локальные теги | вход: нет полей | выход: stdout `git tag --list` + `structured.tags` | git process (run_bounded_git) | Windows / macOS / Linux |
| `git_tag_create` | Создаёт легковесный или аннотированный тег | вход: name, commit?, message? | выход: текст `Tag '<name>' created` + `structured.tag` | git process (run_bounded_git) | Windows / macOS / Linux |
| `git_tag_delete` | Удаляет локальный тег (`git tag -d`) | вход: name | выход: stdout git tag -d + `structured.tag` | git process (run_bounded_git) | Windows / macOS / Linux |
| `git_stash_list` | Перечисляет stash-записи | вход: нет полей | выход: stdout `git stash list` + `structured.stashes` | git process (run_bounded_git) | Windows / macOS / Linux |
| `git_stash_push` | Кладёт изменения рабочего дерева в новый stash | вход: message?, include_untracked (bool, default false) | выход: stdout git stash push + `structured.include_untracked` | git process (run_bounded_git) | Windows / macOS / Linux |
| `git_stash_pop` | Применяет stash и удаляет его из списка | вход: index? | выход: stdout git stash pop + `structured.index` | git process (run_bounded_git) | Windows / macOS / Linux |
| `git_stash_apply` | Применяет stash, оставляя его в списке | вход: index? | выход: stdout git stash apply + `structured.index` | git process (run_bounded_git) | Windows / macOS / Linux |
| `git_stash_drop` | Удаляет stash без применения | вход: index? | выход: stdout git stash drop + `structured.index` | git process (run_bounded_git) | Windows / macOS / Linux |
| `git_remote_list` | Показывает remote'ы и их URL (`git remote -v`) | вход: нет полей | выход: stdout + `structured.remotes` | git process (run_bounded_git) | Windows / macOS / Linux |
| `git_remote_add` | Добавляет remote с URL | вход: name, url | выход: stdout git remote add + `structured.remote/url` | git process (run_bounded_git) | Windows / macOS / Linux |
| `git_remote_remove` | Удаляет настроенный remote | вход: name | выход: stdout git remote remove + `structured.remote` | git process (run_bounded_git) | Windows / macOS / Linux |
| `git_worktree_create` | Создаёт detached-worktree Core в `.evohime/worktrees/<id>` | вход: worktree_id, base_commit | выход: текст + `structured.worktree_id/root_ref/base_commit/detached/status` | git process (run_bounded_git) | Windows / macOS / Linux |
| `git_worktree_remove` | Удаляет только чистый Core-worktree (грязный блокируется) | вход: worktree_id | выход: текст + `structured.worktree_id/status/unintegrated_changes` | git process (run_bounded_git) | Windows / macOS / Linux |
| `git_worktree_preflight` | Проверяет worktree на грязь и совпадение с базой (без изменений) | вход: worktree_id, base_commit | выход: `structured.current_head/base_commit/base_match/dirty/integration` | git process (run_bounded_git) | Windows / macOS / Linux |
| `cargo_build` | Собирает проект (`cargo build`) | вход: release (bool), package?, features? | выход: stdout; ошибка при ненулевом коде | cargo process (run_bounded_command) | Windows / macOS / Linux (cargo в PATH) |
| `cargo_test` | Запускает тесты (`cargo test`) | вход: test_name?, package?, lib (bool), doc (bool) | выход: stdout/stderr в structured + success (без ошибки инструмента) | cargo process (run_bounded_command) | Windows / macOS / Linux |
| `cargo_fmt` | Форматирует код (`cargo fmt`), либо проверяет (`--check`) | вход: check (bool) | выход: текст «Code formatted» / «Code is properly formatted»; при check-расхождении ошибка | cargo process (run_bounded_command) | Windows / macOS / Linux |
| `cargo_clippy` | Линтует (`cargo clippy -- -D warnings`) | вход: package?, all_targets (bool) | выход: stdout; ошибка при любом предупреждении | cargo process (run_bounded_command) | Windows / macOS / Linux |
| `cargo_check` | Проверяет типы без сборки (`cargo check`) | вход: package? | выход: stdout + `structured.action=check` | cargo process (run_bounded_command) | Windows / macOS / Linux |
| `app_open` | Открывает приложение из локального каталога по названию/алиасу | вход: app (строка-название, не путь) | выход: `Открыто: <title> (PID: <pid>)` + `structured.app_id/title/path/pid` | прямой spawn процесса (на Windows — CreateProcess с флагами detach) | Windows-only по факту: каталог из `%SystemRoot%`/`App Paths`; на не-Windows только ветка spawn без наполнения каталога |
| `app_list` | Показывает, что умеет открывать `app_open` (фильтр, лимит) | вход: query?, limit? (1..200, default 60) | выход: перечисление названий + `structured.apps/total` | чтение каталога в памяти (std fs, реестр) | Windows-ориентирован (реестр/SystemRoot); на не-Windows каталог почти пуст |
| `web_fetch` | Скачивает URL по HTTP(S) и возвращает ограниченный текстовый ответ (API, JSON, XML, raw) | вход: url, max_chars?, timeout_ms? | выход: текст в output; structured {url, final_url, status_code, content_type, text, truncated} | HTTP | Windows, Linux, macOS |
| `browser_open_page` | Загружает HTML-страницу и отдаёт title, description, основной текст и первые 12 ссылок | вход: url, max_chars?, timeout_ms? | выход: текстовая сводка Title/URL/Description/текст/Links; structured {url, final_url, status_code, title, description, text, links} | HTTP | Windows, Linux, macOS |
| `browser_extract` | Извлекает из страницы элементы по CSS-селектору, опционально значение атрибута | вход: url, selector, attribute?, limit?, timeout_ms? | выход: pretty-JSON массив {text, attribute?}; structured {url, final_url, selector, count, items} | HTTP | Windows, Linux, macOS |
| `browser_session_navigate` | Retired-заглушка: всегда падает до типизированного Core IPC browser surface | вход: {} (закрытая пустая схема) | выход: нет, ошибка `legacy_disabled` | pure (fail-closed заглушка) | Windows, Linux, macOS |
| `browser_session_read` | Retired-заглушка: чтение «текущей вкладки» больше не исполняется | вход: {} (закрытая пустая схема) | выход: нет, ошибка `legacy_disabled` | pure (fail-closed заглушка) | Windows, Linux, macOS |
| `browser_session_click` | Retired-заглушка: клик по CSS-селектору больше не исполняется | вход: {} (закрытая пустая схема) | выход: нет, ошибка `legacy_disabled` | pure (fail-closed заглушка) | Windows, Linux, macOS |
| `browser_session_screenshot` | Retired-заглушка: PNG-скриншот больше не создаётся | вход: {} (закрытая пустая схема) | выход: нет, ошибка `legacy_disabled` | pure (fail-closed заглушка) | Windows, Linux, macOS |
| `browser_session_type` | Retired-заглушка: ввод текста в элемент больше не исполняется | вход: {} (закрытая пустая схема) | выход: нет, ошибка `legacy_disabled` | pure (fail-closed заглушка) | Windows, Linux, macOS |
| `browser_session_close` | Retired-заглушка: закрытие вкладки больше не исполняется | вход: {} (закрытая пустая схема) | выход: нет, ошибка `legacy_disabled` | pure (fail-closed заглушка) | Windows, Linux, macOS |
| `image_generate` | Генерирует одно изображение по явной просьбе пользователя моделью, выбранной в Settings | вход: prompt (1..8192 байт, единственное поле) | выход: в tool-runtime всегда ошибка; реальный результат (артефакты, метаданные) строит Core image runtime | Core runtime (сетевой вызов провайдера) | Windows, Linux, macOS |
| `mcp_call` | Отправляет один JSON-RPC запрос к разрешённому MCP-серверу (обычно tools/call) | вход: server_id + tool_name (или url), method, params?, timeout_ms? | выход: pretty-JSON JSON-RPC ответ (до 8 КиБ); structured {url, final_url, request, status_code, response} | HTTP (MCP Streamable) | Windows, Linux, macOS |
| `mcp_discover` | Перечисляет включённые инструменты настроенных MCP-серверов из Core-owned registry | вход: server_id?, max_tools? | выход: JSON {servers, tool_count, truncated, note} | pure (in-memory registry, без сети) | Windows, Linux, macOS |
| `archive_create` | Создаёт tar, tar.gz/gz или zip из файла либо каталога workspace | вход: source, destination, format?, dry_run? | выход: «Archive created: <имя>»; structured {action, format, source, destination, success} | file I/O + внешние `tar`/`zip` | Windows (tar встроен, zip нужен отдельно), Linux, macOS |
| `archive_extract` | Распаковывает ZIP или TAR(.gz) в workspace с защитой от traversal и лимитами | вход: archive, destination?, dry_run? | выход: «Archive extracted to <путь>»; structured {action, archive, destination, success} | file I/O (zip, tar, flate2 в процессе) | Windows, Linux, macOS |
| `archive_list` | Показывает список записей архива | вход: archive | выход: stdout листинга; structured {action, archive, entries[]} | file I/O + внешние `tar`/`unzip` | Windows (tar встроен, unzip нужен отдельно), Linux, macOS |
| `archive_read` | Читает ограниченный диапазон байт одной записи архива без распаковки | вход: archive, entry, offset_bytes?, limit_bytes? | выход: JSON в output; structured {archive, entry, entry_size_bytes, offset_bytes, returned_bytes, next_offset_bytes, truncated, encoding, content} | file I/O (zip, tar, flate2) | Windows, Linux, macOS |
| `eva_workspace_read_file` | Читает текстовый файл из изолированного self-development чекаута | вход: path | выход: текст файла (≤512 КиБ) + structured {path, content} | file I/O в adapter tool-runtime (Rust Core), fail-closed вне Core | Windows |
| `eva_workspace_write_file` | Пишет (создаёт/перезаписывает) файл в изолированном self-development чекауте с записью хэша в TestGate | вход: path, content | выход: `updated <path>` + structured {path, bytes} | file I/O в adapter tool-runtime (Rust Core) | Windows |
| `eva_workspace_run_command` | Запускает одну allow-list команду проверки в чекауте и фиксирует прохождение теста | вход: command | выход: exit_code, stdout, stderr (каждый ≤512 КиБ) | shell (tokio Command + ProcessGuard) | Windows |
| `eva_workspace_git_status` | Показывает короткий статус ветки в изолированном чекауте | вход: `{}` | выход: `git status --short --branch` (JSON: action/stdout/stderr/exit_code) | shell (git.exe) | Windows |
| `eva_workspace_git_diff` | Показывает незакоммиченный diff в изолированном чекауте | вход: `{}` | выход: `git diff --` | shell (git.exe) | Windows |
| `eva_workspace_git_commit` | Коммитит только пути, изменённые через `eva_workspace_write_file`, после успешного теста | вход: message (1..256 байт) | выход: результат `git commit --only` (exit_code/stdout/stderr) | shell (git.exe) | Windows |
| `eva_workspace_git_push` | Пушит HEAD в `origin` только после зелёного теста и совпадения HEAD | вход: `{}` | выход: `git push --porcelain origin HEAD` | shell (git.exe) | Windows |
| `run_agent` | Запускает субагента с отдельным промптом и read-only бюджетом (глубина 1, без вложенности) | вход: prompt, max_steps?, timeout_ms?, model_route? (`max_steps` без верхнего потолка, по умолчанию 8) | выход: финальный ответ субагента (≤32 КиБ), structured {summary, depth, read_only, step_budget, truncated} | internal Core (`ToolAgent::execute_agent_run`, вложенный agent loop); registry adapter всегда падает | Windows |
| `hive_delegate_agent` | Делегирует шаг специализированной роли Hive (researcher, planner, implementer, tester, reviewer, releaser, architect, custom) | вход: role, prompt, agent_name?, department?, plan_summary?, scope?, acceptance_criteria?, max_steps?, timeout_ms?, model_route? | выход: сводка дочернего агента (≤24 КиБ) + structured с ролью и глубиной | internal Core (`execute_hive_delegate_agent`) | Windows |
| `hive_register_role` | Регистрирует новую роль/сектор Hive и сохраняет её в SQLite | вход: role, display_name, department, objective, capabilities?, strategy? | выход: подтверждение регистрации роли и списка инструментов | internal Core + SQLite (`execute_hive_register_role`) | Windows |
| `memory_search` | Ищет по структурированной памяти проекта (facts, constraints, experience, playbooks) | вход: query, limit? (1..50, по умолчанию 10) | выход: список совпадений scope/kind/content/score + structured {query, count, matches} | internal Core + SQLite (`journal.search_workspace_memory`) | Windows |
| `goal_create` | Создаёт и закрепляет Core Goal за текущим чатом с проверяемыми критериями | вход: objective, success_criteria? (≤16), continuation_budget? (1..50) | выход: `goal_create: created goal ...` + structured {goal_id, objective, goal_status, criteria} | internal Core + SQLite (`GoalRuntime::create`), критерии проверяет отдельный ревьюер | Windows |
| `goal_verify` | Отмечает критерий цели выполненным по подтверждённому наблюдению инструмента из текущей задачи | вход: goal_id, criterion_id, evidence_ref, evidence_summary | выход: статус цели и оставшиеся критерии + structured {goal_id, criterion_id, goal_status, completed_count, total_count, remaining_criteria} | internal Core + SQLite (`GoalRuntime::verify_criterion`) | Windows |
| `run_analysis` | Выполняет одно ограниченное вычисление в принадлежащем Core Persistent Analysis Kernel | вход: operation (json_parse, csv_summary, json_select, object_put), args (≤16 КиБ), logical_name?, type_hint?, sensitivity? | выход: inline-результат (≤512 КиБ) или ссылка на объект + structured {kernel_id, operation, sensitivity, provenance, result/object} | internal Core через trait `KernelHost` (без host — fail-closed) | Windows |
| `workflow_get_catalog` | Возвращает каталог фиксированных шаблонов workflow и их доступность | вход: `{}` | выход: JSON-массив шаблонов {template_id, version, name, description, inputs, available, unavailable_reason} | internal Core (`execute_workflow_tool`, adapter всегда падает) | Windows |
| `workflow_start` | Запускает фиксированный шаблон workflow с валидацией графа и идемпотентностью | вход: template_id, inputs (объект строк), idempotency_key? | выход: `Workflow запущен: <run_id>` + structured {run_id, state, error_code} | internal Core (`WorkflowRuntime::start` + фоновой driver) | Windows |
| `workflow_get_status` | Читает ограниченную проекцию запуска workflow в текущем workspace | вход: run_id | выход: JSON-проекция запуска (узлы, состояния) | internal Core (`WorkflowRuntime::projection`) | Windows |
| `workflow_cancel` | Запрашивает кооперативную отмену запуска в текущем workspace | вход: run_id | выход: `Workflow cancellation requested: <bool>` + structured {run_id, cancelled, error_code} | internal Core (`journal.request_workflow_cancel` + driver) | Windows |
| `utility_base64_encode` | Кодирует текст в стандартный Base64 | вход: text (≤256 КиБ) | выход: base64-строка (≤512 КиБ) + structured {encoding, value} | pure (локальный dispatcher `developer_utilities`) | любая (чистый Rust, без I/O) |
| `utility_base64_decode` | Декодирует стандартный Base64 в UTF-8 текст | вход: text (≤256 КиБ) | выход: декодированный текст + structured {encoding: utf8, value} | pure (локальный dispatcher) | любая (чистый Rust) |
| `utility_hash_sha256` | Считает SHA-256 от текста | вход: text (≤256 КиБ) | выход: hex-дайджест + structured {algorithm: sha256, digest} | pure (локальный dispatcher) | любая (чистый Rust) |
| `utility_hash_sha512` | Считает SHA-512 от текста | вход: text (≤256 КиБ) | выход: hex-дайджест + structured {algorithm: sha512, digest} | pure (локальный dispatcher) | любая (чистый Rust) |
| `utility_json_format` | Проверяет и форматирует JSON с отступами | вход: text (валидный JSON, ≤256 КиБ) | выход: pretty-JSON + structured {valid: true, value} | pure (локальный dispatcher) | любая (чистый Rust) |
| `utility_json_minify` | Проверяет и сжимает JSON без отступов | вход: text (валидный JSON, ≤256 КиБ) | выход: компакт-JSON + structured {valid: true, value} | pure (локальный dispatcher) | любая (чистый Rust) |
| `utility_uuid_v4` | Генерирует случайный UUID v4 | вход: `{}` (опции запрещены) | выход: UUID v4 + structured {value, random: true} | pure + secure RNG (`Uuid::new_v4`) | любая (чистый Rust) |
| `utility_token_generate` | Генерирует криптостойкий токен в URL-safe Base64 без padding | вход: bytes? (1..128, по умолчанию 32) | выход: токен + structured {value, bytes, telemetry: redacted} | pure + secure RNG (`rand::rngs::SysRng`) | любая (чистый Rust) |
| `utility_text_case_convert` | Переводит текст в один из стилей регистра | вход: text (≤256 КиБ), mode? (lower, upper, snake, kebab, camel; по умолчанию lower) | выход: преобразованный текст + structured {mode, value} | pure (локальный dispatcher) | любая (чистый Rust) |

## 1. Как устроен runtime инструментов EvoHime

### 1.1 Где живут инструменты

Граница проходит по одной линии: Electron UI ничего не знает о workspace, SQLite или инструментах, он рисует состояние, которое пришло из Core. Вызов инструмента идёт сверху вниз:

`Electron renderer` → `preload (contextBridge)` → `Electron main (shell-bridge)` → канал `desktop-ipc-v1` → `evohime-core` (IPC-мост, журнал, approvals) → `evohime-tool-runtime` (реестр, policy, sandbox, таймаут) → конкретный адаптер в `crates/tool-runtime/src/tools/*.rs` → ОС (файлы, процессы, сеть).

| Слой | Файл | Ответственность |
| --- | --- | --- |
| Electron renderer | `desktop/evohime-electron/src/renderer/` | отображение состояния, никакой бизнес-логики |
| Preload | `desktop/evohime-electron/src/preload/index.ts` | узкий `contextBridge`-API для renderer |
| Electron main | `desktop/evohime-electron/src/main/shell-bridge.ts` | переводит вызовы renderer в команды `desktop-ipc-v1`, не трогает workspace/БД |
| IPC-контракт | `crates/desktop-ipc/src/lib.rs`, `transport.rs`, `session.rs` | protobuf-сообщения, кадры, лимиты, аутентификация сессии |
| IPC-безопасность Windows | `crates/desktop-ipc/src/windows_security.rs` | SID/logon-session, named pipe |
| IPC-сокет Linux | `crates/desktop-ipc/src/unix_runtime.rs` | приватный unix-сокет для headless CLI |
| Транспорт Core | `crates/evohime-core/src/main.rs` | поднимает pipe (`--cli-server` на Linux), открывает журнал, создаёт реестр |
| Команды Core | `crates/evohime-core/src/ipc_bridge*.rs` | приём команд IPC, сессии, проекции состояния |
| Шлюз инструментов Core | `crates/evohime-core/src/core_agent_receipts.rs` | `preflight` → durable receipt → исполнение |
| Политика прав | `crates/permissions/src/lib.rs` | `PermissionEngine`: режимы, grants, approvals, audit |
| Runtime инструментов | `crates/tool-runtime/src/registry.rs` | `ToolRegistry`, permission-loop, dispatch, timeout, отмена |
| Манифест и схемы | `crates/tool-runtime/src/manifest.rs` | `ToolManifest`, `builtin_input_schema` |
| Адаптеры инструментов | `crates/tool-runtime/src/tools/*.rs` | реализация каждого инструмента |
| Ограничители | `crates/tool-runtime/src/{sandbox,ssrf,network_capability,execution_policy_profiles,shell_env,risk}.rs` | пути, сеть, окружение, риск |
| Реестр модулей адаптеров | `crates/tool-runtime/src/tools/mod.rs` | объявления `pub mod` для всех семейств инструментов |

`crates/evohime-tools-workspace` и `crates/evohime-tools-exec` — это отдельные сервисные бинарники-модули, в реестр агентских инструментов (`BUILTIN_TOOL_COUNT`) они не входят.

Крейт `tool-runtime` — библиотека; его публичная поверхность собирается в `crates/tool-runtime/src/lib.rs:25-36`:

```rust
// crates/tool-runtime/src/lib.rs:25-36
mod registry;
/// Workspace file operations guarded against revision races.
pub mod revision_safe_workspace_files;
mod risk;
mod sandbox;
mod shell_env;
mod ssrf;
/// Bounded tool lifecycle telemetry.
pub mod telemetry;
/// Catalog and status for available toolkits.
pub mod toolkit;
mod tools;
```

Реестр создаётся одной функцией `ToolRegistry::bootstrap()`; количество зарегистрированных инструментов зафиксировано константой, и отдельный тест сверяет её с фактическим результатом (`crates/tool-runtime/src/registry.rs:265-271`):

```rust
// crates/tool-runtime/src/registry.rs:265-271
/// Number of tools registered by [`ToolRegistry::bootstrap`].
///
/// Single source of truth for diagnostics that compare registered tools with
/// the expected declared surface. A test asserts equality with the actual
/// bootstrap result, so updating `bootstrap` without this constant fails the
/// test suite.
pub const BUILTIN_TOOL_COUNT: usize = 105;
```

Владелец реестра — Core: он собирает его при старте и добавляет kernel-host и MCP-серверы (`crates/evohime-core/src/main.rs:236-240`):

```rust
// crates/evohime-core/src/main.rs:236-240
    let tools = std::sync::Arc::new(
        evohime_tool_runtime::ToolRegistry::bootstrap()
            .with_kernel_host(kernel_host.clone())
            .with_mcp_servers(mcp_servers),
    );
```

То же число используется как диагностический сигнал Doctor, но не как фильтр функциональности (`crates/evohime-core/src/ipc_bridge_header.rs:33-38`):

```rust
// crates/evohime-core/src/ipc_bridge_header.rs:33-38
/// Number of tools `ToolRegistry::bootstrap()` is expected to register.
/// Used only as a Doctor health signal (fewer than expected => Warn), never
/// to gate functionality. Kept equal to `BUILTIN_TOOL_COUNT` from
/// `evohime-tool-runtime`, which is asserted against the real bootstrap
/// result by a registry test.
const EXPECTED_TOOL_COUNT: u32 = evohime_tool_runtime::BUILTIN_TOOL_COUNT as u32;
```

### 1.2 Регистрация и манифест

Регистрация статическая. `ToolDefinition` — минимальные данные, нужные для policy и запуска (`crates/tool-runtime/src/registry.rs:136-147`):

```rust
// crates/tool-runtime/src/registry.rs:136-147
/// Static registration data and policy requirements for a tool.
#[derive(Debug, Clone)]
pub struct ToolDefinition {
    /// Stable tool identifier used for dispatch.
    pub name: &'static str,
    /// Short user-facing description of the tool.
    pub description: &'static str,
    /// Permissions checked before the tool can execute.
    pub permissions: &'static [Permission],
    /// Maximum execution duration.
    pub timeout: Duration,
}
```

Из этого описания выводится манифест — единственное место, где вычисляются `side_effect`, `approval`, `workspace_scope`, `timeout_ms` и `output_size_limit` (`crates/tool-runtime/src/registry.rs:149-240`):

```rust
// crates/tool-runtime/src/registry.rs:149-240
impl ToolDefinition {
    /// Статический adapter для legacy builtin-регистраций. Поля registry
    /// остаются source-of-truth до полной миграции деклараций инструментов;
    /// схема при этом всегда явная и fail-closed.
    pub fn manifest(&self) -> crate::ToolManifest {
        let is_utility = crate::tool_namespace(self.name) == "utility";
        // The declared kernel tool grants no filesystem, network or shell
        // authority: it is local computation scoped to the task, and its
        // object writes stay inside the Core-owned kernel session.
        let is_analysis_kernel = self.name == crate::tools::analysis::NAME;
        let is_image_generation = self.name == crate::tools::image_generation::NAME;
        let is_workflow_mutation = matches!(
            self.name,
            crate::tools::workflow::START_NAME | crate::tools::workflow::CANCEL_NAME
        );
        let is_self_development = self.name.starts_with(tools::self_development::TOOL_PREFIX);
        let is_local_computation = is_utility || is_analysis_kernel;
        crate::ToolManifest {
            kind: crate::MANIFEST_KIND.into(),
            tool_id: self.name.into(),
            version: "1.0.0".into(),
            display_name: self.name.into(),
            description: self.description.into(),
            input_schema: crate::builtin_input_schema(self.name),
            output_schema: serde_json::json!({"type":"object"}),
            capability_class: if is_image_generation {
                "image_generation".into()
            } else if is_self_development {
                tools::self_development::CAPABILITY_CLASS.into()
            } else if is_local_computation {
                "local_computation".into()
            } else {
                self.permissions
                    .first()
                    .map(|p| format!("{p:?}"))
                    .unwrap_or_else(|| "none".into())
            },
            side_effect: if is_image_generation {
                crate::SideEffectClass::Network
            } else if is_self_development && self.name == tools::self_development::TOOL_READ_FILE {
                crate::SideEffectClass::ReadOnly
            } else if is_workflow_mutation
                || self.permissions.iter().any(|p| {
                    matches!(
                        p,
                        Permission::FilesystemWrite
                            | Permission::ShellExecute
                            | Permission::ScriptExecute
                            | Permission::GitWrite
                    )
                })
            {
                crate::SideEffectClass::Mutating
            } else {
                crate::SideEffectClass::ReadOnly
            },
            provider_identity: "builtin".into(),
            required_permissions: self.permissions.to_vec(),
            approval: if self.permissions.is_empty() {
                crate::ApprovalMode::Never
            } else {
                crate::ApprovalMode::OnPermission
            },
            workspace_scope: if is_analysis_kernel
                || is_image_generation
                || crate::tool_namespace(self.name) == "workflow"
            {
                "task".into()
            } else {
                "workspace".into()
            },
            network_domains: vec![],
            secret_references: vec![],
            timeout_ms: self.timeout.as_millis().min(u64::MAX as u128) as u64,
            output_size_limit: if is_utility {
                crate::developer_utilities::MAX_OUTPUT_BYTES as u64
            } else if is_analysis_kernel {
                crate::tools::analysis::MAX_INLINE_RESULT_BYTES as u64
            } else {
                512 * 1024
            },
            retry_class: "bounded".into(),
            supports_cancellation: true,
            origin: crate::ToolOrigin::Builtin,
            source_reference: "evohime://builtin".into(),
            package_hash: None,
            license: None,
            compatible_core: ">=0.1".into(),
            protocol_version: "1".into(),
        }
    }
}
```

Схема манифеста (`crates/tool-runtime/src/manifest.rs:651-704`):

```rust
// crates/tool-runtime/src/manifest.rs:651-704
/// Versioned description of a tool's interface and execution constraints.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ToolManifest {
    /// Schema discriminator; must equal [`MANIFEST_KIND`].
    pub kind: String,
    /// Stable identifier used to select this tool.
    pub tool_id: String,
    /// Version of the tool implementation.
    pub version: String,
    /// Display label for user-facing surfaces.
    pub display_name: String,
    /// Human-readable description of the tool's purpose.
    pub description: String,
    /// JSON Schema for accepted input; must be an object.
    pub input_schema: Value,
    /// JSON Schema for produced output; must be an object.
    pub output_schema: Value,
    /// Capability category used by policy and discovery.
    pub capability_class: String,
    /// Broad class of effects the tool may perform.
    pub side_effect: SideEffectClass,
    /// Identity of the provider that supplies the implementation.
    pub provider_identity: String,
    /// Permissions required before invocation.
    pub required_permissions: Vec<Permission>,
    /// Approval policy declared by the tool.
    pub approval: ApprovalMode,
    /// Workspace boundary applied to the tool.
    pub workspace_scope: String,
    /// Network hosts the tool may contact.
    pub network_domains: Vec<String>,
    /// Secret identifiers the tool is allowed to reference.
    pub secret_references: Vec<String>,
    /// Maximum call duration in milliseconds.
    pub timeout_ms: u64,
    /// Maximum output size in bytes.
    pub output_size_limit: u64,
    /// Retry behavior category for the implementation.
    pub retry_class: String,
    /// Whether the implementation accepts cancellation.
    pub supports_cancellation: bool,
    /// Origin category of the implementation.
    pub origin: ToolOrigin,
    /// Reference identifying the source of the implementation.
    pub source_reference: String,
    /// Optional package digest for catalog-provided tools.
    pub package_hash: Option<String>,
    /// Optional license identifier for the implementation package.
    pub license: Option<String>,
    /// Core version range supported by this tool.
    pub compatible_core: String,
    /// Tool manifest protocol version.
    pub protocol_version: String,
}
```

Классы эффектов и режимы approval (`crates/tool-runtime/src/manifest.rs:625-649`):

```rust
// crates/tool-runtime/src/manifest.rs:625-649
/// Declared class of effects a tool may cause.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum SideEffectClass {
    /// The tool reads or computes without changing external state.
    ReadOnly,
    /// The tool may change workspace or application state.
    Mutating,
    /// The tool may remove or irreversibly replace data.
    Destructive,
    /// The tool communicates with a network service.
    Network,
}

/// Approval requirement applied before a tool call is dispatched.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ApprovalMode {
    /// The tool never requires a separate approval.
    Never,
    /// Approval is required when permission policy requests it.
    OnPermission,
    /// Every invocation requires an approval decision.
    Always,
}
```

Что означают поля манифеста на практике:

- `permissions` (`required_permissions`) — список `Permission`, который policy проверяет по очереди. Пустой список = инструмент не требует ни одного права (например `read`).
- `timeout` → `timeout_ms`: жёсткий дедлайн одного вызова в миллисекундах; по нему строится `tokio::time::timeout`.
- `side_effect`: `Network` для `image_generate`, `Mutating` при любом праве записи/шелла/скрипта/git-write или workflow-мутации, иначе `ReadOnly`. `Destructive` в этом выводе не выставляется.
- `approval`: `Never`, если прав нет, иначе `OnPermission` (решение принимает `PermissionEngine`, а не сам инструмент).
- `workspace_scope`: `"task"` для `run_analysis`, `image_generate` и всех `workflow_*`; `"workspace"` для остальных.
- `output_size_limit`: 512 KiB по умолчанию, `developer_utilities::MAX_OUTPUT_BYTES` для `utility_*`, `analysis::MAX_INLINE_RESULT_BYTES` для `run_analysis`.
- `network_domains` и `secret_references` у builtin всегда пустые; сетевые ограничения живут в `ssrf.rs`/`network_capability.rs`.
- `retry_class = "bounded"`, `supports_cancellation = true`, `origin = Builtin`, `protocol_version = "1"`, `compatible_core = ">=0.1"`.

Регистрация складывает описание и заранее посчитанный манифест в две карты (`crates/tool-runtime/src/registry.rs:1051-1071`):

```rust
// crates/tool-runtime/src/registry.rs:1051-1071
    /// Adds or replaces a registration and its derived manifest.
    pub fn register(&mut self, definition: ToolDefinition) {
        let manifest = definition.manifest();
        self.manifest_cache.insert(definition.name, manifest);
        self.tools.insert(definition.name, definition);
    }

    /// Returns registered tools in stable name order.
    pub fn list(&self) -> Vec<&ToolDefinition> {
        let mut items: Vec<_> = self.tools.values().collect();
        items.sort_by_key(|tool| tool.name);
        items
    }

    /// Returns cached manifests in stable tool-name order.
    pub fn manifests(&self) -> Vec<crate::ToolManifest> {
        self.list()
            .into_iter()
            .filter_map(|tool| self.manifest_cache.get(tool.name).cloned())
            .collect()
    }
```

`bootstrap` — это длинный список `register(...)` и циклов по таблицам `(name, description, permissions, timeout)`. Начало (`crates/tool-runtime/src/registry.rs:382-394`):

```rust
// crates/tool-runtime/src/registry.rs:382-394
    pub fn bootstrap() -> Self {
        Self::bootstrap_with_permissions(PermissionEngine::new())
    }

    /// Creates a builtin registry backed by the supplied permission engine.
    pub fn bootstrap_with_permissions(permissions: PermissionEngine) -> Self {
        let mut registry = Self::with_permissions(permissions);
        registry.register(ToolDefinition {
            name: tools::agent::NAME,
            description: tools::agent::DESCRIPTION,
            permissions: tools::agent::PERMISSIONS,
            timeout: tools::agent::TIMEOUT,
        });
```

Конец — цикл по self-development инструментам и возврат реестра (`crates/tool-runtime/src/registry.rs:983-998`):

```rust
// crates/tool-runtime/src/registry.rs:983-998
        ] {
            let timeout = if name == tools::self_development::TOOL_RUN_COMMAND {
                tools::self_development::COMMAND_TIMEOUT
            } else {
                timeout
            };
            registry.register(ToolDefinition {
                name,
                description,
                permissions,
                timeout,
            });
        }

        registry
    }
```

### 1.3 Схема аргументов

Схемы входов строит `builtin_input_schema(tool_id)` в `manifest.rs`. Хелпер `object` сразу ставит `additionalProperties: false`, поэтому любая схема по умолчанию закрыта (`crates/tool-runtime/src/manifest.rs:67-73`):

```rust
// crates/tool-runtime/src/manifest.rs:67-73
/// Canonical input-schema catalog for builtin tools.  The registry and Core
/// both consume this function; tool implementations remain responsible for
/// semantic validation after the structural contract has been checked.
pub fn builtin_input_schema(tool_id: &str) -> Value {
    let string = |description: &str| serde_json::json!({"type":"string","description":description});
    let integer = || serde_json::json!({"type":"integer","minimum":1});
    let object = |properties: Value, required: &[&str]| serde_json::json!({"type":"object","properties":properties,"required":required,"additionalProperties":false});
```

Пример закрытой схемы с `anyOf` (`crates/tool-runtime/src/manifest.rs:197-213`):

```rust
// crates/tool-runtime/src/manifest.rs:197-213
        "file_delete" => serde_json::json!({
            "type": "object",
            "properties": {
                "path": string("Logical namespace/path"),
                "recursive": {
                    "type": "boolean",
                    "description": "Required (true) when deleting a directory; omit or false for files"
                },
                "expected_hash": string("Required when deleting a file (SHA-256 content_hash from read); omit when deleting a directory")
            },
            "required": ["path"],
            "anyOf": [
                {"required": ["expected_hash"]},
                {"required": ["recursive"]}
            ],
            "additionalProperties": false
        }),
```

`dry_run` не пишется в каждой ветке, а добавляется в конце для фиксированного списка инструментов (`crates/tool-runtime/src/manifest.rs:581-611`):

```rust
// crates/tool-runtime/src/manifest.rs:581-611
    if matches!(
        tool_id,
        "write"
            | "edit"
            | "file_delete"
            | "file_move"
            | "file_copy"
            | "bash"
            | "shell"
            | "run_script"
            | "git_commit"
            | "git_reset"
            | "git_rebase"
            | "git_push"
            | "git_merge"
            | "archive_create"
            | "archive_extract"
    ) {
        if let Some(properties) = schema.get_mut("properties").and_then(Value::as_object_mut) {
            properties.insert(
                "dry_run".into(),
                serde_json::json!({
                    "type": "boolean",
                    "default": false,
                    "description": "Preview the operation without approval or side effects"
                }),
            );
        }
    }
    schema
}
```

Валидация разделена на два уровня.

1) Структурный контракт объявлен схемой и проверяется в рантайме при каждом вызове: `ToolRegistry` сверяет аргументы с `input_schema` манифеста до передачи адаптеру, на обычном пути и на пути после approval (`crates/tool-runtime/src/registry.rs`). Лишнее поле, неверный тип или пропущенный обязательный аргумент дают `ToolError::InvalidInput` с именем инструмента. Скомпилированный `jsonschema::Validator` кэшируется по паре «id инструмента + текст схемы» (`crates/tool-runtime/src/input_schema.rs`), поэтому перерегистрация с другой схемой не переиспользует устаревший валидатор, а несобираемая схема отклоняет вызов, а не пропускает его. Служебный флаг `dry_run` снимается до проверки: это флаг реестра, а не аргумент инструмента. Верхнеуровневые `null` тоже снимаются: IPC-мосты и Core кодируют отсутствующий необязательный аргумент как явный `null`, а пустой конверт `null` означает «аргументов нет»; вложенные объекты (`mcp_call.params`) при этом не меняются. В адаптер уходит именно нормализованный конверт, поэтому он видит ровно то, что прошло проверку. Инструменты, которые Core исполняет сам (`image_generate`, `sqlite_*`), проходят проверку в своих Core-адаптерах. `ToolManifest::validate` дополнительно запрещает `additionalProperties: true` и нулевые лимиты (`crates/tool-runtime/src/manifest.rs`, фрагмент ниже), а тесты компилируют каждую объявленную схему через `jsonschema::validator_for`.
2) Семантическая проверка конкретного входа остаётся в адаптере. Большинство адаптеров десериализует вход в типизированную структуру через `serde_json::from_value` и возвращает `ToolError::InvalidInput` при несоответствии; часть структур помечена `#[serde(deny_unknown_fields)]` (например `crates/tool-runtime/src/tools/filesystem_advanced.rs:98`), а `edit` дополнительно проверяет режим патча (`crates/tool-runtime/src/registry.rs`):

```rust
// crates/tool-runtime/src/registry.rs
        if dry_run_requested(&input) && DRY_RUN_TOOLS.contains(&name) {
            return Ok(dry_run_preview(name, &input));
        }
        self.validate_declared_input(name, &input)?;
        if name == tools::patch::NAME {
            tools::patch::validate_input(&input)?;
        }
```

```rust
// crates/tool-runtime/src/tools/patch.rs:85-89
pub(crate) fn validate_input(value: &Value) -> Result<(), ToolError> {
    let input: Input =
        serde_json::from_value(value.clone()).map_err(|error| invalid_input(error.to_string()))?;
    parse_mode(&input).map(|_| ())
}
```

Проверка манифеста (`crates/tool-runtime/src/manifest.rs:726-758`):

```rust
// crates/tool-runtime/src/manifest.rs:726-758
impl ToolManifest {
    /// Checks required fields, object schemas, strict properties, and limits.
    pub fn validate(&self) -> Result<(), ManifestError> {
        if self.kind != MANIFEST_KIND {
            return Err(ManifestError::WrongKind);
        }
        for (n, v) in [
            ("tool_id", &self.tool_id),
            ("version", &self.version),
            ("provider_identity", &self.provider_identity),
            ("compatible_core", &self.compatible_core),
            ("protocol_version", &self.protocol_version),
        ] {
            if v.trim().is_empty() {
                return Err(ManifestError::EmptyField(n));
            }
        }
        for (name, schema) in [
            ("input", &self.input_schema),
            ("output", &self.output_schema),
        ] {
            if !schema.is_object() {
                return Err(ManifestError::InvalidSchema(name));
            }
            if schema.get("additionalProperties") == Some(&Value::Bool(true)) {
                return Err(ManifestError::PermissiveSchema);
            }
        }
        if self.timeout_ms == 0 || self.output_size_limit == 0 {
            return Err(ManifestError::InvalidLimits);
        }
        Ok(())
    }
```

Кроме аргументов инструментов, `jsonschema` в рантайме используется для контрактов дочерних агентов: содержимое ответа ребёнка проверяется по схеме из контракта (`crates/evohime-core/src/child_contracts.rs:519-541`):

```rust
// crates/evohime-core/src/child_contracts.rs:519-541
    /// Checks content against the configured schema and size limits.
    pub fn validate_content(&self, content: &str) -> Result<(), ContractError> {
        if let Some(max_bytes) = self.max_bytes {
            if content.len() > max_bytes {
                return Err(ContractError::ContentTooLarge {
                    actual: content.len(),
                    max: max_bytes,
                });
            }
        }
        if let Some(schema) = &self.json_schema {
            let schema_value: serde_json::Value = serde_json::from_str(schema)
                .map_err(|_| ContractError::SchemaValidation("schema is not valid JSON".into()))?;
            let compiled = jsonschema::validator_for(&schema_value)
                .map_err(|error| ContractError::SchemaValidation(error.to_string()))?;
            let value: serde_json::Value = serde_json::from_str(content)
                .map_err(|_| ContractError::SchemaValidation("content is not valid JSON".into()))?;
            if let Err(error) = compiled.validate(&value) {
                return Err(ContractError::SchemaValidation(error.to_string()));
            }
        }
        Ok(())
    }
```

### 1.4 Путь вызова: policy, approval, timeout, отмена

Точка входа — `execute_with_cancellation`: она сама принимает решение по правам, при необходимости создаёт approval и возвращает `NeedsApproval`, и только потом запускает адаптер (`crates/tool-runtime/src/registry.rs:1184-1275`):

```rust
// crates/tool-runtime/src/registry.rs:1184-1275
    /// Executes subject to policy, timeout, and caller cancellation.
    pub async fn execute_with_cancellation(
        &self,
        ctx: &ToolContext,
        name: &str,
        input: Value,
        cancellation: CancellationToken,
    ) -> Result<ToolResult, ToolError> {
        let name = self.resolve_tool_id(name).unwrap_or(name);
        if name.starts_with(tools::self_development::TOOL_PREFIX)
            && !tools::self_development::profile_permitted(
                ctx.self_development_profile.as_deref().unwrap_or_default(),
                ctx.agent_depth,
            )
        {
            return Err(ToolError::PermissionDenied(
                tools::self_development::DENIED_PERMISSION,
            ));
        }
        if name.starts_with(tools::self_development::TOOL_PREFIX)
            && ctx.eva_workspace_root.is_none()
        {
            return Err(ToolError::PermissionDenied(
                tools::self_development::DENIED_PERMISSION,
            ));
        }
        let definition = self
            .tools
            .get(name)
            .ok_or_else(|| ToolError::UnknownTool(name.to_string()))?;

        if dry_run_requested(&input) && DRY_RUN_TOOLS.contains(&name) {
            return Ok(dry_run_preview(name, &input));
        }
        if name == tools::patch::NAME {
            tools::patch::validate_input(&input)?;
        }

        let scope = scope_from_context(ctx, name, &input)?;
        let command = command_from_context(ctx, name, &input)?;
        let canonical_subject = canonical_policy_subject(ctx, name, &input, command.as_deref())?;
        let preview = approval_preview(name, &scope, command.as_deref(), &input);
        for permission in definition.permissions {
            let check = evohime_permissions::PermissionCheck {
                session_id: ctx.session_id,
                path: Some(scope.as_str()),
                command: command.as_deref(),
            };
            let decision = self
                .resolve_permission(name, *permission, &check, canonical_subject.as_deref())
                .await;
            match decision {
                PermissionDecision::Allowed => {}
                PermissionDecision::Denied => return Err(ToolError::PermissionDenied(*permission)),
                PermissionDecision::NeedsApproval => {
                    let approval = self
                        .permissions
                        .create_approval_scoped_for_call_with_command_and_preview(
                            evohime_permissions::CallIdentity {
                                task_id: ctx.task_id,
                                session_id: ctx.session_id,
                                tool_name: name,
                                permission: *permission,
                                scope: &scope,
                                input: &input,
                            },
                            command.clone(),
                            preview.clone(),
                        )
                        .await;
                    return Err(ToolError::NeedsApproval(Box::new(ApprovalRequired {
                        tool: name.to_string(),
                        permission: *permission,
                        scope: approval.scope,
                        approval_id: approval.id,
                        input: input.clone(),
                        preview: approval.preview,
                    })));
                }
            }
        }

        let execution = self.dispatch_builtin(ctx, name, input, cancellation.clone());

        tokio::select! {
            _ = cancellation.cancelled() => Err(ToolError::Execution("tool cancelled".to_string())),
            result = tokio::time::timeout(definition.timeout, execution) => match result {
                Ok(result) => result,
                Err(_) => Err(ToolError::TimedOut(definition.timeout)),
            },
        }
    }
```

`execute_after_durable_approval` — второй, «разрешённый» путь. Core уже атомарно списал durable approval (receipt), поэтому повторно создавать approval нельзя; здесь допускается `NeedsApproval`, но жёсткий `Denied` по-прежнему блокирует вызов (`crates/tool-runtime/src/registry.rs:1463-1548`):

```rust
// crates/tool-runtime/src/registry.rs:1463-1548
    /// Executes after Core has durably claimed approval for this call.
    pub async fn execute_after_durable_approval(
        &self,
        ctx: &ToolContext,
        name: &str,
        input: Value,
        cancellation: CancellationToken,
    ) -> Result<ToolResult, ToolError> {
        let name = self.resolve_tool_id(name).unwrap_or(name);
        if dry_run_requested(&input) && DRY_RUN_TOOLS.contains(&name) {
            let mut preview = dry_run_preview(name, &input);
            if name == tools::archive::EXTRACT_NAME {
                let listing_input = serde_json::json!({
                    "archive": input.get("archive").cloned().unwrap_or(Value::Null)
                });
                if let Ok(listing) = tools::archive::list(ctx, listing_input).await {
                    if let Some(entries) = listing.structured.get("entries") {
                        preview.structured["entries"] = entries.clone();
                        preview.output = format!(
                            "Dry run for {name}: no changes were made\n{entries}",
                            entries = entries
                        );
                    }
                }
            }
            return Ok(preview);
        }
        let input = without_dry_run(&input);
        if name.starts_with(tools::self_development::TOOL_PREFIX)
            && !tools::self_development::profile_permitted(
                ctx.self_development_profile.as_deref().unwrap_or_default(),
                ctx.agent_depth,
            )
        {
            return Err(ToolError::PermissionDenied(
                tools::self_development::DENIED_PERMISSION,
            ));
        }
        if name.starts_with(tools::self_development::TOOL_PREFIX)
            && ctx.eva_workspace_root.is_none()
        {
            return Err(ToolError::PermissionDenied(
                tools::self_development::DENIED_PERMISSION,
            ));
        }
        let definition = self
            .tools
            .get(name)
            .ok_or_else(|| ToolError::UnknownTool(name.to_string()))?;
        // Approval is an authorization result, not a substitute for the
        // tool's input validator. Keep the post-approval path fail-closed
        // when a caller constructs an approval outside `execute`.
        if name == tools::patch::NAME {
            tools::patch::validate_input(&input)?;
        }
        let scope = scope_from_context(ctx, name, &input)?;
        let command = command_from_context(ctx, name, &input)?;
        let canonical_subject = canonical_policy_subject(ctx, name, &input, command.as_deref())?;
        for permission in definition.permissions {
            let check = evohime_permissions::PermissionCheck {
                session_id: ctx.session_id,
                path: Some(scope.as_str()),
                command: command.as_deref(),
            };
            let decision = self
                .resolve_permission(name, *permission, &check, canonical_subject.as_deref())
                .await;
            // A durable receipt approval is the authorization for this call: Core
            // claims it before invoking this method. `NeedsApproval` is
            // therefore expected when the approval did not open a session-wide
            // mode (`BrowserAccess` and `McpCall` never do), so the loop only
            // re-applies hard policy denials that appeared between the intent
            // and the execution.
            if matches!(decision, evohime_permissions::PermissionDecision::Denied) {
                return Err(ToolError::PermissionDenied(*permission));
            }
        }
        let execution = self.dispatch_builtin(ctx, name, input, cancellation.clone());
        tokio::select! {
            _ = cancellation.cancelled() => Err(ToolError::Execution("tool cancelled".to_string())),
            result = tokio::time::timeout(definition.timeout, execution) => match result {
                Ok(result) => result,
                Err(_) => Err(ToolError::TimedOut(definition.timeout)),
            },
        }
    }
```

Разница по шагам:

| Шаг | `execute_with_cancellation` | `execute_after_durable_approval` |
| --- | --- | --- |
| dry-run | `dry_run_preview` | расширенный dry-run (`archive_extract` добавляет listing) |
| input checks | dry-run, `patch::validate_input` | dry-run, `patch::validate_input` |
| scope/subject | строятся | строятся заново (защита от подмены между намерением и запуском) |
| policy loop | `Allowed` → дальше, `Denied` → ошибка, `NeedsApproval` → создать approval и вернуть `NeedsApproval` | `Denied` → ошибка, `NeedsApproval` игнорируется (approval уже списан Core) |
| запуск | `dispatch_builtin` + `select!` с отменой и `timeout(definition.timeout)` | то же самое |

Есть ещё `execute_after_approval` — совместимая обёртка только для тестов (`#[cfg(test)]`, `crates/tool-runtime/src/registry.rs:1550-1595`): она списывает in-memory approval через `claim_approval_for_call` и затем вызывает `execute_after_durable_approval`. В проде Core сначала пишет durable receipt и вызывает `execute_after_durable_approval` напрямую (`crates/evohime-core/src/core_agent_receipts.rs:456-480`):

```rust
// crates/evohime-core/src/core_agent_receipts.rs:456-480
    pub(super) async fn execute_tool_after_approval(
        &self,
        context: &ToolContext,
        name: &str,
        input: serde_json::Value,
        cancellation: CancellationToken,
    ) -> Result<evohime_tool_runtime::ToolResult, evohime_tool_runtime::ToolError> {
        if name == evohime_tool_runtime::image_generation::NAME {
            return self
                .execute_image_generation_tool(context, input, cancellation)
                .await;
        }
        if matches!(
            name,
            evohime_tool_runtime::sqlite_inspect::NAME
                | evohime_tool_runtime::sqlite_inspect::SCHEMA_NAME
                | evohime_tool_runtime::sqlite_inspect::QUERY_NAME
        ) {
            crate::sqlite_inspection_tool::execute(context, name, input, cancellation).await
        } else {
            self.tools
                .execute_after_durable_approval(context, name, input, cancellation)
                .await
        }
    }
```

Решения `Allowed/Denied/NeedsApproval` принимает `PermissionEngine`. Приоритет правил описан в самом коде (`crates/permissions/src/lib.rs:524-620`):

```rust
// crates/permissions/src/lib.rs:524-620
    /// Resolve decision with path/session overrides.
    ///
    /// Priority (most specific first):
    /// 1. a matching hard policy `Deny` (cannot be overridden)
    /// 2. matching path grant (session-scoped preferred over global)
    /// 3. session permission mode
    /// 4. matching policy `Allow`/`Ask`
    /// 5. global mode
    ///
    /// Resolves a capability check using the path and command in `check`.
    pub async fn check_scoped(
        &self,
        permission: Permission,
        check: &PermissionCheck<'_>,
    ) -> PermissionDecision {
        self.check_scoped_inner(permission, check, None).await
    }

    async fn check_scoped_inner(
        &self,
        permission: Permission,
        check: &PermissionCheck<'_>,
        canonical_subject: Option<&str>,
    ) -> PermissionDecision {
        self.purge_expired_grants().await;

        let subject = canonical_subject
            .map(normalize_scope_path)
            .or_else(|| {
                check
                    .command
                    .map(str::to_owned)
                    .or_else(|| check.path.map(normalize_scope_path))
            })
            .unwrap_or_else(|| "workspace".to_string());
        let policy_mode = self.policy_rules.read().await.resolve(permission, &subject);
        if policy_mode == Some(PermissionMode::Deny) {
            tracing::trace!(
                permission = ?permission,
                subject = ?subject,
                "permission denied by hard policy rule"
            );
            return PermissionDecision::Denied;
        }

        if let Some(path) = check.path.map(normalize_scope_path) {
            if let Some(mode) = self
                .find_path_mode(permission, &path, check.session_id)
                .await
            {
                tracing::trace!(
                    permission = ?permission,
                    path = ?path,
                    session_id = ?check.session_id,
                    mode = ?mode,
                    "permission resolved by path grant"
                );
                return mode_to_decision(mode);
            }
        }

        if let Some(session_id) = check.session_id {
            if let Some(mode) = self
                .session_modes
                .read()
                .await
                .get(&(session_id, permission))
                .copied()
            {
                tracing::trace!(
                    permission = ?permission,
                    session_id = ?session_id,
                    mode = ?mode,
                    "permission resolved by session override"
                );
                return mode_to_decision(mode);
            }
        }

        if let Some(mode) = policy_mode {
            tracing::trace!(
                permission = ?permission,
                subject = ?subject,
                mode = ?mode,
                "permission resolved by policy rule"
            );
            return mode_to_decision(mode);
        }

        let mode = self.mode(permission).await;
        tracing::trace!(
            permission = ?permission,
            mode = ?mode,
            "permission resolved by global mode"
        );
        mode_to_decision(mode)
    }
```

Приоритет важен: hard `Deny` нельзя обойти ни сессией, ни path-grant, ни режимом «полный доступ».

Режимы по умолчанию заданы в `PermissionEngine::new` (`crates/permissions/src/lib.rs:358-383`): чтение и `GitRead` — `Allow`, запись/шелл/скрипт/git-write/browser/MCP/memory — `Ask`, микрофон — `Deny`. Approval создаётся привязанным к точному вызову (`task_id + session_id + tool + permission + scope + input hash`), а при исполнении списывается атомарно, чтобы один approval не сработал дважды (`crates/permissions/src/lib.rs:843-867`):

```rust
// crates/permissions/src/lib.rs:843-867
    /// Atomically claim a granted approval for execution.
    ///
    /// Approval tokens are deliberately consumed before the tool starts. This
    /// prevents concurrent or replayed requests from executing the same
    /// approved mutation twice. A failed tool call must request a fresh
    /// approval rather than silently reusing the old authorization.
    pub async fn claim_approval_for_call(
        &self,
        id: Uuid,
        call: CallIdentity<'_>,
    ) -> Option<ApprovalState> {
        let mut approvals = self.approvals.write().await;
        let matches = approvals
            .get(&id)
            .is_some_and(|record| call.matches(&record.request));
        if !matches {
            return None;
        }

        let state = approvals.get(&id).map(|record| record.state)?;
        if state == ApprovalState::Granted {
            approvals.remove(&id);
        }
        Some(state)
    }
```

Типы решения (`crates/permissions/src/lib.rs:81-90`):

```rust
// crates/permissions/src/lib.rs:81-90
/// Result of resolving a permission check.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PermissionDecision {
    /// The operation is allowed by the effective policy.
    Allowed,
    /// The operation requires an approval token.
    NeedsApproval,
    /// The operation is denied.
    Denied,
}
```

Кроме того, `preflight` делает тот же расчёт, но ничего не создаёт и не исполняет: Core использует его, чтобы записать durable pre-receipt до любого эффекта (`crates/tool-runtime/src/registry.rs:1106-1171`):

```rust
// crates/tool-runtime/src/registry.rs:1106-1171
    pub async fn preflight(
        &self,
        ctx: &ToolContext,
        name: &str,
        input: &Value,
    ) -> Result<ToolPreflightDecision, ToolError> {
        let name = self.resolve_tool_id(name).unwrap_or(name);
        if name.starts_with(tools::self_development::TOOL_PREFIX)
            && !tools::self_development::profile_permitted(
                ctx.self_development_profile.as_deref().unwrap_or_default(),
                ctx.agent_depth,
            )
        {
            return Ok(ToolPreflightDecision::Denied(
                tools::self_development::DENIED_PERMISSION,
            ));
        }
        if name.starts_with(tools::self_development::TOOL_PREFIX)
            && ctx.eva_workspace_root.is_none()
        {
            return Ok(ToolPreflightDecision::Denied(
                tools::self_development::DENIED_PERMISSION,
            ));
        }
        let definition = self
            .tools
            .get(name)
            .ok_or_else(|| ToolError::UnknownTool(name.to_owned()))?;
        if dry_run_requested(input) && DRY_RUN_TOOLS.contains(&name) {
            return Ok(ToolPreflightDecision::Allowed {
                scope: String::new(),
                preview: approval_preview(name, "", None, input),
            });
        }
        if name == tools::patch::NAME {
            tools::patch::validate_input(input)?;
        }
        let scope = scope_from_context(ctx, name, input)?;
        let command = command_from_context(ctx, name, input)?;
        let subject = canonical_policy_subject(ctx, name, input, command.as_deref())?;
        let preview = approval_preview(name, &scope, command.as_deref(), input);
        for permission in definition.permissions {
            let check = evohime_permissions::PermissionCheck {
                session_id: ctx.session_id,
                path: Some(scope.as_str()),
                command: command.as_deref(),
            };
            let decision = self
                .resolve_permission(name, *permission, &check, subject.as_deref())
                .await;
            match decision {
                PermissionDecision::Allowed => {}
                PermissionDecision::Denied => {
                    return Ok(ToolPreflightDecision::Denied(*permission));
                }
                PermissionDecision::NeedsApproval => {
                    return Ok(ToolPreflightDecision::ApprovalRequired {
                        permission: *permission,
                        scope,
                        preview,
                    });
                }
            }
        }
        Ok(ToolPreflightDecision::Allowed { scope, preview })
    }
```

Таймаут — всегда `definition.timeout`, обёрнутый в `tokio::time::timeout`; отмена — `CancellationToken`, гоняемый через `tokio::select!`. При отмене возвращается `ToolError::Execution("tool cancelled")`, при истечении — `ToolError::TimedOut`. Для параллельных вызовов есть `execute_parallel`, который просто запускает `execute_with_cancellation` для каждого входа через `join_all` (`crates/tool-runtime/src/registry.rs:1612-1627`).

### 1.5 Sandbox и ограничения путей

`WorkspaceSandbox` хранит только канонический корень. Никакой отдельной проверки строки `".."` нет: обход блокируется тем, что путь канонизируется и затем проверяется по компонентам через `Path::starts_with` (`crates/tool-runtime/src/sandbox.rs:5-96`):

```rust
// crates/tool-runtime/src/sandbox.rs:5-96
/// Resolves filesystem paths beneath a canonical workspace root.
#[derive(Debug, Clone)]
pub struct WorkspaceSandbox {
    root: PathBuf,
}

impl WorkspaceSandbox {
    /// Canonicalizes and validates a directory to use as the workspace root.
    pub fn new(root: impl AsRef<Path>) -> Result<Self, ToolError> {
        let root = root
            .as_ref()
            .canonicalize()
            .map_err(|e| ToolError::Execution(format!("workspace root invalid: {e}")))?;
        if !root.is_dir() {
            return Err(ToolError::Execution(
                "workspace root is not a directory".into(),
            ));
        }
        Ok(Self { root })
    }

    /// Returns the canonical workspace root.
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Resolves an existing workspace-relative path for a filesystem read.
    pub fn resolve_existing(&self, path: &str) -> Result<PathBuf, ToolError> {
        self.resolve_existing_for_tool(path, "workspace")
    }

    /// Resolves an existing path and attributes missing-resource errors to `tool`.
    pub fn resolve_existing_for_tool(&self, path: &str, tool: &str) -> Result<PathBuf, ToolError> {
        let candidate = self.root.join(path);
        let resolved = match candidate.canonicalize() {
            Ok(resolved) => resolved,
            Err(error) => {
                if let Some(recovered) = self.find_unique_suffix(path) {
                    return self.ensure_inside(recovered, Permission::FilesystemRead);
                }
                return Err(ToolError::NotFound {
                    tool: tool.to_string(),
                    path: path.to_string(),
                    hint: format!("; {error}; {}", self.recovery_hint(&candidate, path)),
                });
            }
        };
        self.ensure_inside(resolved, Permission::FilesystemRead)
    }

    /// Resolves a new or existing path for writing without leaving the workspace.
    pub fn resolve_for_write(&self, path: &str) -> Result<PathBuf, ToolError> {
        let candidate = self.root.join(path);
        let parent = candidate.parent().ok_or_else(|| ToolError::InvalidInput {
            tool: "write".into(),
            message: "path has no parent".into(),
        })?;
        let mut existing_parent = parent;
        while !existing_parent.exists() {
            existing_parent =
                existing_parent
                    .parent()
                    .ok_or(ToolError::WorkspaceBoundaryDenied(
                        Permission::FilesystemWrite,
                    ))?;
        }
        let canonical_parent = existing_parent
            .canonicalize()
            .map_err(|e| ToolError::Execution(format!("parent path invalid: {e}")))?;
        let suffix = parent
            .strip_prefix(existing_parent)
            .map_err(|_| ToolError::WorkspaceBoundaryDenied(Permission::FilesystemWrite))?;
        let resolved = canonical_parent
            .join(suffix)
            .join(
                candidate
                    .file_name()
                    .ok_or_else(|| ToolError::InvalidInput {
                        tool: "write".into(),
                        message: "path is empty".into(),
                    })?,
            );
        self.ensure_inside(resolved, Permission::FilesystemWrite)
    }

    fn ensure_inside(&self, path: PathBuf, permission: Permission) -> Result<PathBuf, ToolError> {
        if path.starts_with(&self.root) {
            Ok(path)
        } else {
            Err(ToolError::WorkspaceBoundaryDenied(permission))
        }
    }
```

Дополнительно есть восстановление уникального суффикса: если канонизация не удалась, sandbox ищет единственное совпадение по хвосту пути и **пропускает симлинки** (`crates/tool-runtime/src/sandbox.rs:128-165`):

```rust
// crates/tool-runtime/src/sandbox.rs:128-165
    fn find_unique_suffix(&self, requested: &str) -> Option<PathBuf> {
        let requested = Path::new(requested);
        if requested.is_absolute() {
            return None;
        }
        let mut pending = vec![self.root.clone()];
        let mut matches = Vec::new();
        while let Some(directory) = pending.pop() {
            let Ok(entries) = std::fs::read_dir(directory) else {
                continue;
            };
            for entry in entries.filter_map(Result::ok) {
                let path = entry.path();
                let Ok(file_type) = entry.file_type() else {
                    continue;
                };
                if file_type.is_symlink() {
                    continue;
                }
                let is_match = path
                    .strip_prefix(&self.root)
                    .map(|relative| relative.ends_with(requested))
                    .unwrap_or(false);
                if is_match {
                    if let Ok(resolved) = path.canonicalize() {
                        matches.push(resolved);
                        if matches.len() > 1 {
                            return None;
                        }
                    }
                }
                if file_type.is_dir() {
                    pending.push(path);
                }
            }
        }
        matches.pop()
    }
```

Как это работает по случаям:

- `..` и `../x`: `root.join("../x")` канонизируется в путь вне корня, `starts_with(root)` даёт `false` → `WorkspaceBoundaryDenied`.
- Абсолютный путь: `PathBuf::join` с абсолютным аргументом заменяет корень, поэтому путь сразу оказывается вне workspace и отклоняется.
- Симлинк наружу: `canonicalize` разыменовывает его, итог снова проверяется `starts_with`; при поиске суффикса симлинки вообще не рассматриваются.
- Запись нового файла: ищется ближайший существующий родитель, он канонизируется, остаток пути приклеивается к каноническому родителю и проверяется той же границей.
- Лимиты размера в sandbox не задаются; лимиты вывода задаёт манифест (`output_size_limit`) и профили процессов.

### 1.6 Сетевые ограничения

Два независимых слоя. Первый — SSRF-защита `ssrf.rs`: схема, отсутствие credentials, блокировка известных имён, разбор IP и DNS-резолвинг с проверкой **каждого** полученного адреса (`crates/tool-runtime/src/ssrf.rs:128-160`):

```rust
// crates/tool-runtime/src/ssrf.rs:128-160
/// Validate scheme/host/IP (and DNS resolution for domain names).
pub fn assert_safe_http_url(url: &Url) -> Result<(), String> {
    match url.scheme() {
        "http" | "https" => {}
        _ => return Err("url must use http or https".into()),
    }
    if !url.username().is_empty() || url.password().is_some() {
        return Err("url must not include credentials".into());
    }
    let Some(host) = url.host_str() else {
        return Err("url host is required".into());
    };
    if allow_private_targets() {
        return Ok(());
    }
    if let Ok(ip) = host.parse::<IpAddr>() {
        return assert_safe_ip(ip);
    }
    assert_safe_hostname(host)?;
    let port = url.port_or_known_default().unwrap_or(80);
    let addrs = (host, port)
        .to_socket_addrs()
        .map_err(|error| format!("dns lookup failed for {host}: {error}"))?;
    let mut saw_any = false;
    for addr in addrs {
        saw_any = true;
        assert_safe_ip(addr.ip())?;
    }
    if !saw_any {
        return Err(format!("dns lookup returned no addresses for {host}"));
    }
    Ok(())
}
```

DNS-rebinding закрывается проверкой фактического peer-адреса уже после соединения (`crates/tool-runtime/src/ssrf.rs:162-173`, `175-194`):

```rust
// crates/tool-runtime/src/ssrf.rs:162-194
/// Validate the address selected for the actual connection, not only the
/// address observed by the preflight DNS lookup. This closes the common DNS
/// rebinding window between URL validation and socket establishment.
pub fn assert_safe_peer(peer: Option<SocketAddr>) -> Result<(), String> {
    if allow_private_targets() {
        return Ok(());
    }
    let Some(peer) = peer else {
        return Err("http connection peer address is unavailable".into());
    };
    assert_safe_ip(peer.ip())
}

pub fn assert_safe_hostname(hostname: &str) -> Result<(), String> {
    let host = hostname.trim().trim_end_matches('.').to_ascii_lowercase();
    if host.is_empty() {
        return Err("url host is required".into());
    }
    if BLOCKED_HOSTNAMES.contains(&host.as_str()) || host.ends_with(".localhost") {
        return Err(format!("blocked hostname: {hostname}"));
    }
    if host.ends_with(".local") || host.ends_with(".internal") {
        return Err(format!("blocked special-use hostname: {hostname}"));
    }
    Ok(())
}

pub fn assert_safe_ip(ip: IpAddr) -> Result<(), String> {
    if is_blocked_ip(ip) {
        return Err(format!("blocked address: {ip}"));
    }
    Ok(())
}
```

Какие адреса запрещены (`crates/tool-runtime/src/ssrf.rs:196-231`):

```rust
// crates/tool-runtime/src/ssrf.rs:196-231
pub fn is_blocked_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => is_blocked_v4(v4),
        IpAddr::V6(v6) => is_blocked_v6(v6),
    }
}

fn is_blocked_v4(ip: Ipv4Addr) -> bool {
    ip.is_loopback()
        || ip.is_private()
        || ip.is_link_local()
        || ip.is_broadcast()
        || ip.is_unspecified()
        || ip.is_multicast()
        || is_cgnat(ip)
        || ip.octets() == [169, 254, 169, 254] // cloud metadata
}

fn is_cgnat(ip: Ipv4Addr) -> bool {
    let octets = ip.octets();
    octets[0] == 100 && (octets[1] & 0xc0) == 64
}

fn is_blocked_v6(ip: Ipv6Addr) -> bool {
    if ip.is_loopback() || ip.is_unspecified() || ip.is_multicast() {
        return true;
    }
    if ip.is_unique_local() || ip.is_unicast_link_local() {
        return true;
    }
    // IPv4-mapped
    if let Some(v4) = ip.to_ipv4_mapped() {
        return is_blocked_v4(v4);
    }
    false
}
```

Список заблокированных имён (`crates/tool-runtime/src/ssrf.rs:11-17`):

```rust
// crates/tool-runtime/src/ssrf.rs:11-17
const BLOCKED_HOSTNAMES: &[&str] = &[
    "localhost",
    "localhost.localdomain",
    "metadata",
    "metadata.google.internal",
    "metadata.goog",
];
```

Allow-list хостов — отдельная проверка, которую вызывает сетевой адаптер со своим именем переменной окружения (`crates/tool-runtime/src/ssrf.rs:90-126`):

```rust
// crates/tool-runtime/src/ssrf.rs:90-126
/// Parse comma-separated host allowlist from an env var. Empty / unset → `None`.
pub fn host_allowlist_from_env(var: &str) -> Option<Vec<String>> {
    let raw = std::env::var(var).ok()?;
    let hosts = parse_host_allowlist(&raw);
    if hosts.is_empty() {
        None
    } else {
        Some(hosts)
    }
}

pub fn parse_host_allowlist(raw: &str) -> Vec<String> {
    raw.split(',')
        .map(|part| part.trim().trim_end_matches('.').to_ascii_lowercase())
        .filter(|part| !part.is_empty())
        .collect()
}

/// Effective allowlist: thread override, else env var.
pub fn effective_host_allowlist(env_var: &str) -> Option<Vec<String>> {
    if let Some(override_value) = HOST_ALLOWLIST_OVERRIDE.with(|cell| cell.borrow().clone()) {
        return override_value;
    }
    host_allowlist_from_env(env_var)
}

pub fn assert_host_in_allowlist(url: &Url, hosts: &[String]) -> Result<(), String> {
    let Some(host) = url.host_str() else {
        return Err("url host is required".into());
    };
    let normalized = host.trim_end_matches('.').to_ascii_lowercase();
    if hosts.iter().any(|allowed| allowed == &normalized) {
        Ok(())
    } else {
        Err(format!("host not in allowlist: {host}"))
    }
}
```

Глобальный переключатель private-целей — переменная `EVOHIME_SSRF_ALLOW_PRIVATE` с per-thread override для тестов (`crates/tool-runtime/src/ssrf.rs:47-64`): значение `1/true/yes/on` разрешает private и loopback. По умолчанию — запрещено.

Второй слой — `network_capability.rs`: он вообще не делает I/O, только оценивает бюджет и домен до запроса. Жёсткие потолки (`crates/tool-runtime/src/network_capability.rs:12-23`):

```rust
// crates/tool-runtime/src/network_capability.rs:12-23
/// Maximum number of unique HTTPS hostnames in one policy.
pub const MAX_ALLOWED_DOMAINS: usize = 64;
/// Maximum accepted hostname length in bytes.
pub const MAX_DOMAIN_BYTES: usize = 253;
/// Hard ceiling for an allowed response body in bytes.
pub const MAX_RESPONSE_BYTES: u64 = 16 * 1024 * 1024;
/// Hard ceiling for a network request latency budget in milliseconds.
pub const MAX_LATENCY_MS: u64 = 120_000;
/// Hard ceiling for an estimated request cost in millionths of a currency unit.
pub const MAX_COST_MICROS: u64 = 1_000_000;
/// Maximum length of a machine-readable denial reason.
pub const MAX_REASON_BYTES: usize = 96;
```

Сама оценка (`crates/tool-runtime/src/network_capability.rs:198-238`):

```rust
// crates/tool-runtime/src/network_capability.rs:198-238
    pub fn evaluate(&self, request: &NetworkRequest) -> NetworkDecision {
        if request.cancelled {
            return NetworkDecision::deny("cancelled");
        }
        if request.expected_response_bytes > self.max_response_bytes {
            return NetworkDecision::deny("response_budget_exceeded");
        }
        if request.expected_latency_ms > self.max_latency_ms {
            return NetworkDecision::deny("latency_budget_exceeded");
        }
        if request.estimated_cost_micros > self.max_cost_micros {
            return NetworkDecision::deny("cost_budget_exceeded");
        }
        if request.refresh && !self.allow_refresh {
            return NetworkDecision::deny("refresh_denied");
        }

        let Ok(url) = Url::parse(&request.url) else {
            return NetworkDecision::deny("invalid_url");
        };
        if url.scheme() != "https" {
            return NetworkDecision::deny("https_required");
        }
        if !url.username().is_empty() || url.password().is_some() {
            return NetworkDecision::deny("url_credentials_denied");
        }
        let Some(host) = url.host_str().map(str::to_ascii_lowercase) else {
            return NetworkDecision::deny("missing_host");
        };
        if is_ssrf_host(&host) {
            return NetworkDecision::deny("ssrf_target_denied");
        }
        if !self
            .allowed_domains
            .iter()
            .any(|domain| host == *domain || host.ends_with(&format!(".{domain}")))
        {
            return NetworkDecision::deny("domain_not_allowlisted");
        }
        NetworkDecision::allow()
    }
```

Итого: `ssrf.rs` — обязательная проверка перед соединением (URL + DNS + фактический peer), `network_capability.rs` — декларативный бюджет/allow-list, `EVOHIME_SSRF_ALLOW_PRIVATE` — единственный escape hatch.

### 1.7 Профили исполнения и таймауты

Любой процесс (`bash`, `shell`, `run_script`) запускается по профилю `restricted-process-v1`. Константы (`crates/tool-runtime/src/execution_policy_profiles.rs:14-21`):

```rust
// crates/tool-runtime/src/execution_policy_profiles.rs:14-21
/// Version of the runtime execution-profile contract.
pub const CONTRACT_VERSION: u32 = 1;
/// Maximum profile identifier length in bytes.
pub const MAX_PROFILE_ID: usize = 64;
/// Hard maximum process timeout in milliseconds (5 minutes).
pub const MAX_TIMEOUT_MS: u64 = 300_000;
/// Hard maximum captured output size in bytes.
pub const MAX_OUTPUT_BYTES: usize = 1024 * 1024;
```

Профиль по умолчанию и его проверка (`crates/tool-runtime/src/execution_policy_profiles.rs:118-198`):

```rust
// crates/tool-runtime/src/execution_policy_profiles.rs:118-198
impl ExecutionPolicyProfile {
    /// Builds the current restrictive default profile for a process tool.
    ///
    /// ```
    /// use evohime_tool_runtime::execution_policy_profiles::ExecutionPolicyProfile;
    /// let profile = ExecutionPolicyProfile::default_for("bash").unwrap();
    /// assert!(profile.validate().is_ok());
    /// ```
    pub fn default_for(tool: &str) -> Result<Self, ExecutionPolicyError> {
        if !matches!(tool, "bash" | "run_script" | "shell") {
            return Err(ExecutionPolicyError::UnsupportedTool);
        }
        Ok(Self {
            schema_version: CONTRACT_VERSION,
            profile_id: "restricted-process-v1".into(),
            version: 1,
            backend: if cfg!(windows) {
                BackendRequirement::WindowsJobObject
            } else {
                BackendRequirement::Portable
            },
            sandbox_required: cfg!(windows),
            network: NetworkPolicy::Deny,
            environment: EnvironmentPolicy::ScrubbedAllowlist,
            timeout_ms: MAX_TIMEOUT_MS,
            max_output_bytes: MAX_OUTPUT_BYTES,
            kill_process_tree: true,
        })
    }

    /// Checks contract version, bounds, and mandatory process-tree cleanup.
    pub fn validate(&self) -> Result<(), ExecutionPolicyError> {
        if self.schema_version != CONTRACT_VERSION {
            return Err(ExecutionPolicyError::UnsupportedVersion(
                self.schema_version,
            ));
        }
        if self.profile_id.is_empty() || self.profile_id.len() > MAX_PROFILE_ID {
            return Err(ExecutionPolicyError::InvalidProfile("profile_id bound"));
        }
        if self.version == 0 || self.timeout_ms == 0 || self.timeout_ms > MAX_TIMEOUT_MS {
            return Err(ExecutionPolicyError::InvalidProfile(
                "timeout/version bound",
            ));
        }
        if self.max_output_bytes == 0 || self.max_output_bytes > MAX_OUTPUT_BYTES {
            return Err(ExecutionPolicyError::InvalidProfile("output bound"));
        }
        if !self.kill_process_tree {
            return Err(ExecutionPolicyError::InvalidProfile(
                "tree cleanup is required",
            ));
        }
        if self.sandbox_required
            && !cfg!(windows)
            && self.backend == BackendRequirement::WindowsJobObject
        {
            return Err(ExecutionPolicyError::BackendUnavailable);
        }
        Ok(())
    }

    /// Resolves and hashes the built-in profile for an approved process tool.
    pub fn resolve(tool: &str) -> Result<ResolvedExecutionProfile, ExecutionPolicyError> {
        let profile = Self::default_for(tool)?;
        profile.validate()?;
        let canonical = serde_json::to_vec(&profile)
            .map_err(|_| ExecutionPolicyError::InvalidProfile("canonical serialization"))?;
        let mut hasher = Sha256::new();
        hasher.update(b"evohime-execution-policy-profile-v1\0");
        hasher.update(canonical);
        Ok(ResolvedExecutionProfile {
            backend: match profile.backend {
                BackendRequirement::Portable => "portable".into(),
                BackendRequirement::WindowsJobObject => "windows_job_object".into(),
            },
            profile,
            profile_hash: hex::encode(hasher.finalize()),
        })
    }
}
```

Таймаут процесса — `min(запрошенный, профильный)`, то есть запрос модели не может расширить окно (`crates/tool-runtime/src/execution_policy_profiles.rs:366-375`):

```rust
// crates/tool-runtime/src/execution_policy_profiles.rs:366-375
impl ResolvedExecutionProfile {
    /// Returns the requested timeout capped by the profile maximum.
    pub fn timeout(&self, requested_ms: Option<u64>) -> Duration {
        Duration::from_millis(
            requested_ms
                .unwrap_or(self.profile.timeout_ms)
                .min(self.profile.timeout_ms),
        )
    }
}
```

Важно: `NetworkPolicy::Deny` в профиле — это декларация и проверка аргументов (`validate_process_egress`), а не сетевой sandbox ОС; в коде это прямо оговорено (`crates/tool-runtime/src/execution_policy_profiles.rs:250-256`). `validate_program_name` запрещает запуск интерпретаторов и шеллов, `validate_process_egress` — прямые сетевые клиенты (`curl`, `wget`, `ssh`, `nc`, `ngrok` и т.п.) и комбинации «секрет + upload».

Окружение ребёнка всегда вычищается: по умолчанию проходит только allow-list, а «секретные» имена вырезаются даже при `EVOHIME_SHELL_INHERIT_ENV=1` (`crates/tool-runtime/src/shell_env.rs:14-60`):

```rust
// crates/tool-runtime/src/shell_env.rs:14-60
/// Safe-by-default names (matched case-insensitively).
const DEFAULT_ALLOWLIST: &[&str] = &[
    "path",
    "pathext",
    "systemroot",
    "windir",
    "comspec",
    "temp",
    "tmp",
    "tmpdir",
    "userprofile",
    "homedrive",
    "homepath",
    "home",
    "username",
    "user",
    "logname",
    "appdata",
    "localappdata",
    "programdata",
    "programfiles",
    "programfiles(x86)",
    "number_of_processors",
    "processor_architecture",
    "processor_identifier",
    "os",
    "systemdrive",
    "lang",
    "language",
    "lc_all",
    "lc_ctype",
    "lc_messages",
    "term",
    "colorterm",
    "tz",
    "no_color",
    "force_color",
    "http_proxy",
    "https_proxy",
    "all_proxy",
    "no_proxy",
    "cargo_home",
    "rustup_home",
    "cargo",
    "rustc",
    "codex_model",
];
```

```rust
// crates/tool-runtime/src/shell_env.rs:126-161
pub fn should_pass_env_key(name: &str, inherit_all: bool, extra_allow: &[String]) -> bool {
    if is_secret_env_key(name) {
        return false;
    }
    if inherit_all {
        return true;
    }
    is_allowed_env_key(name, extra_allow)
}

pub fn is_secret_env_key(name: &str) -> bool {
    let lower = name.trim().to_ascii_lowercase();
    if lower.is_empty() {
        return false;
    }
    if SECRET_EXACT.iter().any(|exact| *exact == lower) {
        return true;
    }
    if SECRET_PREFIXES
        .iter()
        .any(|prefix| lower.starts_with(prefix))
    {
        return true;
    }
    SECRET_SUBSTRINGS
        .iter()
        .any(|needle| lower.contains(needle))
}

pub fn is_allowed_env_key(name: &str, extra_allow: &[String]) -> bool {
    let lower = name.trim().to_ascii_lowercase();
    if DEFAULT_ALLOWLIST.iter().any(|allowed| *allowed == lower) {
        return true;
    }
    extra_allow.iter().any(|allowed| allowed == &lower)
}
```

Дополнительно разрешить имена можно через `EVOHIME_SHELL_ENV_ALLOW` (comma-separated). Пользовательские переменные из аргументов инструмента запрещены: `reject_user_environment` возвращает ошибку, если `env` непустой (`crates/tool-runtime/src/execution_policy_profiles.rs:384-394`).

### 1.8 Классификация риска

Риск считается по фактическому вызову (имя + JSON-аргументы) до исполнения и используется для видимого уровня риска и high-risk gate (`crates/tool-runtime/src/risk.rs:1-96`):

```rust
// crates/tool-runtime/src/risk.rs:1-96
use serde_json::Value;

/// Relative impact tier assigned before a tool call is executed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum ToolRiskLevel {
    /// No material side effect is expected.
    None,
    /// Limited side effects with narrow scope.
    Low,
    /// Meaningful changes or external effects may occur.
    Medium,
    /// Arbitrary command execution or similarly broad effects may occur.
    High,
}

impl ToolRiskLevel {
    /// Returns the stable lowercase label used by policy and telemetry.
    pub fn as_str(&self) -> &'static str {
        match self {
            ToolRiskLevel::None => "none",
            ToolRiskLevel::Low => "low",
            ToolRiskLevel::Medium => "medium",
            ToolRiskLevel::High => "high",
        }
    }
}

/// Classifies a resolved tool call (name + actual JSON input) by risk tier.
/// This is evaluated after a concrete tool call has been resolved, before
/// execution begins.
pub fn classify_call_risk(tool_name: &str, input: &Value) -> ToolRiskLevel {
    match tool_name {
        "read"
        | "grep"
        | "glob"
        | "list_dir"
        | "git_status"
        | "git_diff"
        | "git_log"
        | "git_show"
        | "git_blame"
        | "git_list_changed_files"
        | "browser_session_read"
        | "browser_session_screenshot"
        | "goal_create"
        | "goal_verify"
        | "app_list"
        // `run_analysis` лишь считает по уже переданным аргументам: у него нет
        // ни файловых, ни сетевых, ни shell-прав, а объекты остаются внутри
        // task-scoped kernel-сессии.
        | "tool_search"
        | "tool_describe"
        | "skill_load"
        | "run_analysis" => ToolRiskLevel::None,

        // These tools are read-only, but their BrowserAccess or MemorySearch
        // permission is Ask by default, so the visible risk must not claim
        // that approval is impossible.
        "browser_open_page"
        | "browser_extract"
        | "web_fetch"
        | "memory_search"
        | "git_pull"
        | "browser_session_navigate" => ToolRiskLevel::Low,
        "mcp_discover" => ToolRiskLevel::Low,

        "write"
        | "edit"
        | "git_commit"
        | "mcp_call"
        | "browser_session_click"
        | "browser_session_type"
        | "run_agent"
        | "image_generate"
        // Запуск приложения меняет состояние рабочего стола, но не трогает
        // ни файлы, ни сеть от имени пользователя: это `Medium`, а не `High`
        // уровень `bash`, у которого произвольная командная строка.
        | "app_open" => ToolRiskLevel::Medium,

        // `run_script` запускает произвольный код из файла воркспейса, а `shell`
        // — произвольную командную строку платформенной оболочки, поэтому их
        // влияние такое же широкое, как у `bash`.
        "bash" | "git_push" | "git_rebase" | "file_delete" | "eva_workspace_run_command"
        | "run_script" | "shell" => ToolRiskLevel::High,

        // A hard reset discards uncommitted changes; soft and mixed only move
        // repository pointers/index state and retain the working tree.
        // `git_push` is already High for normal pushes and remains High for
        // force=true, so a force request can never bypass the high-risk gate.
        "git_reset" if input.get("mode").and_then(Value::as_str) == Some("hard") => {
            ToolRiskLevel::High
        }

        _ => ToolRiskLevel::Medium,
    }
}
```

Правила:

- `None` — чтение/поиск/git-read/мета-инструменты/`run_analysis`.
- `Low` — read-only, но с `Ask`-правом: `web_fetch`, `memory_search`, `git_pull`, `browser_open_page`, `browser_extract`, `browser_session_navigate`, `mcp_discover`.
- `Medium` — запись и побочные эффекты: `write`, `edit`, `git_commit`, `mcp_call`, `run_agent`, `image_generate`, `app_open`.
- `High` — произвольный код/команда или разрушение: `bash`, `shell`, `run_script`, `file_delete`, `git_push`, `git_rebase`, `eva_workspace_run_command`, а также `git_reset` только при `mode="hard"`.
- Неизвестный инструмент по умолчанию `Medium`, а не `None`; уровни упорядочены (`None < Low < Medium < High`).

### 1.9 ОС

«На какой ОС работает» означает: одно и то же ядро `evohime-core` собирается под две платформы, а часть кода включается условной компиляцией.

- **Windows x64 — основная платформа.** Electron shell, установщик, supervisor, named pipe, Job Objects и каталог приложений собраны здесь. `crates/evohime-core/src/main.rs:56-80` показывает обе ветки: на Windows запускается pipe-сервер (кроме `--console`/`--list-models`), на Linux Core обязан стартовать через `eva` с `--cli-server` и unix-сокетом:

```rust
// crates/evohime-core/src/main.rs:56-80
#[cfg(any(windows, target_os = "linux"))]
async fn run() -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let startup_started = std::time::Instant::now();
    // Console commands never create a pipe. Validate server launches before
    // opening storage or starting background work.
    #[cfg(windows)]
    let pipe_config = if std::env::args().any(|arg| arg == "--console" || arg == "--list-models") {
        None
    } else {
        match launch_context().and_then(evohime_core::PipeServerConfig::from_environment) {
            Ok(config) => Some(config),
            Err(error) => return Err(format!("launch context failed: {error}").into()),
        }
    };
    #[cfg(target_os = "linux")]
    let unix_pipe_config = {
        if !std::env::args().any(|arg| arg == "--cli-server") {
            return Err("Linux Core must be started through `eva`".into());
        }
        let paths = evohime_desktop_ipc::unix_runtime::UnixRuntimePaths::current()?;
        match evohime_core::UnixPipeServerConfig::bind(&paths).await? {
            Some(config) => Some(config),
            None => return Ok(()),
        }
    };
```

- **Linux — headless CLI.** CI собирает и гоняет Core и CLI на Ubuntu (`crates/evohime-core` + `crates/evohime-cli`), проверяя autostart и права на сокет (`.github/workflows/core.yml:39-42`, `:53-55`, `:56-72`):

```yaml
# .github/workflows/core.yml:39-55
jobs:
  linux-cli-runtime:
    name: Core — Linux headless CLI runtime
    runs-on: ubuntu-latest
    steps:
      - uses: actions/checkout@v7
      - uses: dtolnay/rust-toolchain@stable
        with:
          components: rustfmt, clippy
      - name: Cache Rust build
        uses: Swatinem/rust-cache@v2
        with:
          shared-key: rust-linux-core-runtime-${{ runner.arch }}
          cache-on-failure: true
      - run: cargo fmt --all -- --check
      - run: cargo test --locked -p evohime-desktop-ipc
      - run: cargo build --locked --release -p evohime-core -p evohime-cli
```

Платформенно-зависимые места в runtime инструментов:

1. **Оболочка.** Инструмент `shell` на Windows запускает `pwsh`, при его отсутствии — `powershell`, с флагами `-NoProfile -NonInteractive -ExecutionPolicy Bypass -File` и временным `.ps1`; на Unix — `sh` с `.sh`. Там же разные prologue/epilogue, потому что PowerShell иначе печатает ANSI и возвращает 0 при ошибке (`crates/tool-runtime/src/tools/command_shell.rs:59-99`):

```rust
// crates/tool-runtime/src/tools/command_shell.rs:59-99
#[cfg(windows)]
const PLATFORM_SHELL: ShellSpec = ShellSpec {
    candidates: &["pwsh", "powershell"],
    // The execution-policy flag is scoped to this one process: the generated
    // script is a local temporary file, and a machine without `pwsh` must not
    // fail only because Windows PowerShell keeps its default `Restricted`
    // policy. A Group-Policy-enforced policy still takes precedence.
    launcher_flags: &[
        "-NoProfile",
        "-NonInteractive",
        "-ExecutionPolicy",
        "Bypass",
        "-File",
    ],
    script_extension: "ps1",
};

#[cfg(not(windows))]
const PLATFORM_SHELL: ShellSpec = ShellSpec {
    candidates: &["sh"],
    launcher_flags: &[],
    script_extension: "sh",
};

// PowerShell writes non-ASCII output in the console code page, reports exit
// code 0 even when the last command failed, renders errors with ANSI escapes
// and draws progress bars on stderr. The prologue and epilogue align it with
// a regular POSIX shell.
/// Lines prepended to every generated PowerShell script.
#[cfg(windows)]
const PROLOGUE: &str = "$ProgressPreference = 'SilentlyContinue'\ntry { [Console]::OutputEncoding = [System.Text.Encoding]::UTF8 } catch { }\nif ($PSStyle) { $PSStyle.OutputRendering = 'PlainText' }\n";
/// Lines appended to every generated PowerShell script.
#[cfg(windows)]
const EPILOGUE: &str =
    "if (-not $?) { if ($null -ne $LASTEXITCODE) { exit $LASTEXITCODE } else { exit 1 } }\n";
/// `sh` already returns the status of the last command and writes UTF-8.
#[cfg(not(windows))]
const PROLOGUE: &str = "";
/// Nothing is appended to a POSIX shell script.
#[cfg(not(windows))]
const EPILOGUE: &str = "";
```

2. **Process tree cleanup.** На Windows каждый процесс привязывается к Job Object с `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`, поэтому таймаут/отмена убивают всё дерево; профиль по умолчанию выбирает `WindowsJobObject` только на Windows, на остальных — `Portable` (`crates/tool-runtime/src/execution_policy_profiles.rs:130-145`, Job Object — `:448-500+`). `shell.rs` при этом держит guard живым до конца процесса (`crates/tool-runtime/src/tools/shell.rs:209-210`):

```rust
// crates/tool-runtime/src/tools/shell.rs:209-210
    #[cfg(windows)]
    drop(_process_guard);
```

3. **Открытие приложений (`app_open`).** Каталог приложений читается из реестра `App Paths` и `PATH` только на Windows; на других ОС список пуст, то есть `app_open` там фактически ничего не открывает (`crates/tool-runtime/src/app_catalog.rs:788-791`):

```rust
// crates/tool-runtime/src/app_catalog.rs:788-791
#[cfg(not(windows))]
fn read_app_paths() -> Vec<(String, PathBuf)> {
    Vec::new()
}
```

Запуск на Windows отвязывается от Job Object супервизора (`DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP | CREATE_BREAKAWAY_FROM_JOB`), на Unix — обычный spawn (`crates/tool-runtime/src/app_catalog.rs:622-671`):

```rust
// crates/tool-runtime/src/app_catalog.rs:622-671
pub fn launch(entry: &AppEntry) -> std::io::Result<u32> {
    if !entry.exec.is_file() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::NotFound,
            format!("исполняемый файл не найден: {}", entry.exec.display()),
        ));
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;

        const DETACHED_PROCESS: u32 = 0x0000_0008;
        const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
        const CREATE_BREAKAWAY_FROM_JOB: u32 = 0x0100_0000;

        let spawn = |flags: u32| {
            let mut command = std::process::Command::new(&entry.exec);
            command
                .args(&entry.args)
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .creation_flags(flags);
            if let Some(parent) = entry.exec.parent() {
                command.current_dir(parent);
            }
            crate::shell_env::apply_scrubbed_env_std(&mut command);
            command.spawn()
        };
        let flags = DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP | CREATE_BREAKAWAY_FROM_JOB;
        match spawn(flags) {
            Ok(child) => Ok(child.id()),
            Err(error) if error.raw_os_error() == Some(5) => {
                let child = spawn(DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP)?;
                Ok(child.id())
            }
            Err(error) => Err(error),
        }
    }
    #[cfg(not(windows))]
    {
        let mut command = std::process::Command::new(&entry.exec);
        command
            .args(&entry.args)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null());
        Ok(command.spawn()?.id())
    }
}
```

4. **Окружение.** `std::process::Command` (запуск приложения вне tokio) получает то же вычищенное окружение только на Windows-сборке функции (`crates/tool-runtime/src/shell_env.rs:99-107`):

```rust
// crates/tool-runtime/src/shell_env.rs:99-107
/// То же для `std::process::Command`: запуск приложения происходит вне
/// tokio-рантайма, но окружение обязано быть тем же вычищенным.
#[cfg(windows)]
pub fn apply_scrubbed_env_std(command: &mut std::process::Command) {
    command.env_clear();
    for (key, value) in build_child_env(std::env::vars_os()) {
        command.env(key, value);
    }
}
```

5. **Пути.** Windows-пути приводятся к виду с `/`, а префикс extended-length `\\?\` срезается при построении policy-subject (`crates/tool-runtime/src/registry.rs:1753-1756`):

```rust
// crates/tool-runtime/src/registry.rs:1753-1756
    let subject = resolved.display().to_string().replace('\\', "/");
    Ok(Some(
        subject.strip_prefix("//?/").unwrap_or(&subject).to_string(),
    ))
```

6. **IPC-транспорт.** На Windows используется named pipe с проверкой SID/logon-session, на Linux — приватный unix-сокет с правами `600`; модули выбираются по `cfg` (`crates/desktop-ipc/src/lib.rs:28-33`):

```rust
// crates/desktop-ipc/src/lib.rs:28-33
/// Private runtime paths used by the Linux Core and headless CLI endpoints.
#[cfg(target_os = "linux")]
pub mod unix_runtime;
/// Windows-specific IPC security and named-pipe helpers.
#[cfg(windows)]
pub mod windows_security;
```

Чего в Linux-поставке нет: Electron-оболочки и каталога приложений — `app_open` там нечего открывать; UI-слой и Windows-пути не собираются. Чего нет на Windows: unix-сокета и режима `--cli-server`. Всё остальное — реестр, схемы, policy, sandbox, SSRF, риск, таймауты — общий код без `cfg`.

## 2. Файловая система: чтение, запись, правка

Общее для всех инструментов раздела: путь разрешает `WorkspaceSandbox` (`crates/tool-runtime/src/sandbox.rs`) либо ревизионно-безопасная граница `crates/tool-runtime/src/revision_safe_workspace_files.rs`. Таймаут навешивает registry.

`crates/tool-runtime/src/sandbox.rs:5-96` (фрагмент; `recovery_hint` и `find_unique_suffix` не показаны)
```rust
/// Resolves filesystem paths beneath a canonical workspace root.
#[derive(Debug, Clone)]
pub struct WorkspaceSandbox {
    root: PathBuf,
}

impl WorkspaceSandbox {
    /// Canonicalizes and validates a directory to use as the workspace root.
    pub fn new(root: impl AsRef<Path>) -> Result<Self, ToolError> {
        let root = root
            .as_ref()
            .canonicalize()
            .map_err(|e| ToolError::Execution(format!("workspace root invalid: {e}")))?;
        if !root.is_dir() {
            return Err(ToolError::Execution(
                "workspace root is not a directory".into(),
            ));
        }
        Ok(Self { root })
    }

    /// Returns the canonical workspace root.
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Resolves an existing workspace-relative path for a filesystem read.
    pub fn resolve_existing(&self, path: &str) -> Result<PathBuf, ToolError> {
        self.resolve_existing_for_tool(path, "workspace")
    }

    /// Resolves an existing path and attributes missing-resource errors to `tool`.
    pub fn resolve_existing_for_tool(&self, path: &str, tool: &str) -> Result<PathBuf, ToolError> {
        let candidate = self.root.join(path);
        let resolved = match candidate.canonicalize() {
            Ok(resolved) => resolved,
            Err(error) => {
                if let Some(recovered) = self.find_unique_suffix(path) {
                    return self.ensure_inside(recovered, Permission::FilesystemRead);
                }
                return Err(ToolError::NotFound {
                    tool: tool.to_string(),
                    path: path.to_string(),
                    hint: format!("; {error}; {}", self.recovery_hint(&candidate, path)),
                });
            }
        };
        self.ensure_inside(resolved, Permission::FilesystemRead)
    }

    /// Resolves a new or existing path for writing without leaving the workspace.
    pub fn resolve_for_write(&self, path: &str) -> Result<PathBuf, ToolError> {
        let candidate = self.root.join(path);
        let parent = candidate.parent().ok_or_else(|| ToolError::InvalidInput {
            tool: "write".into(),
            message: "path has no parent".into(),
        })?;
        let mut existing_parent = parent;
        while !existing_parent.exists() {
            existing_parent =
                existing_parent
                    .parent()
                    .ok_or(ToolError::WorkspaceBoundaryDenied(
                        Permission::FilesystemWrite,
                    ))?;
        }
        let canonical_parent = existing_parent
            .canonicalize()
            .map_err(|e| ToolError::Execution(format!("parent path invalid: {e}")))?;
        let suffix = parent
            .strip_prefix(existing_parent)
            .map_err(|_| ToolError::WorkspaceBoundaryDenied(Permission::FilesystemWrite))?;
        let resolved = canonical_parent
            .join(suffix)
            .join(
                candidate
                    .file_name()
                    .ok_or_else(|| ToolError::InvalidInput {
                        tool: "write".into(),
                        message: "path is empty".into(),
                    })?,
            );
        self.ensure_inside(resolved, Permission::FilesystemWrite)
    }

    fn ensure_inside(&self, path: PathBuf, permission: Permission) -> Result<PathBuf, ToolError> {
        if path.starts_with(&self.root) {
            Ok(path)
        } else {
            Err(ToolError::WorkspaceBoundaryDenied(permission))
        }
    }
```

`crates/tool-runtime/src/registry.rs:10-55` (контракт ошибок, используется всеми инструментами раздела)
```rust
/// Errors returned while validating, authorizing, or executing a tool call.
#[derive(Debug, Error)]
pub enum ToolError {
    /// No registered tool has the requested name.
    #[error("unknown tool: {0}")]
    UnknownTool(String),
    /// The structured input is invalid for the selected tool.
    #[error("invalid input for {tool}: {message}")]
    InvalidInput {
        /// Tool whose input failed validation.
        tool: String,
        /// Reason the supplied input was rejected.
        message: String,
    },
    /// The permission policy denied the requested operation.
    #[error("permission denied: {0:?}")]
    PermissionDenied(Permission),
    /// A workspace path resolved outside the selected workspace boundary.
    #[error("workspace boundary denied: {0:?}")]
    WorkspaceBoundaryDenied(Permission),
    /// A referenced tool resource does not exist in the workspace.
    #[error("resource not found for {tool}: {path}{hint}")]
    NotFound {
        /// Tool whose operation referenced the missing resource.
        tool: String,
        /// Missing workspace-relative resource path.
        path: String,
        /// Optional diagnostic hint for locating the resource.
        hint: String,
    },
    /// The call requires a matching approval before execution.
    #[error("approval required for {}: {}", .0.tool, .0.approval_id)]
    NeedsApproval(Box<ApprovalRequired>),
    /// The supplied approval does not match this call's identity and input.
    #[error("approval does not match this call")]
    ApprovalMismatch,
    /// The matching approval was denied.
    #[error("approval was denied for this call")]
    ApprovalDenied,
    /// The tool failed while performing its operation.
    #[error("tool execution failed: {0}")]
    Execution(String),
    /// The configured tool deadline elapsed before completion.
    #[error("tool timed out after {0:?}")]
    TimedOut(Duration),
}
```

`crates/tool-runtime/src/registry.rs:1266-1274` (обёртка таймаута и отмены)
```rust
        let execution = self.dispatch_builtin(ctx, name, input, cancellation.clone());

        tokio::select! {
            _ = cancellation.cancelled() => Err(ToolError::Execution("tool cancelled".to_string())),
            result = tokio::time::timeout(definition.timeout, execution) => match result {
                Ok(result) => result,
                Err(_) => Err(ToolError::TimedOut(definition.timeout)),
            },
        }
```

#### `read`
**Файл:** `crates/tool-runtime/src/tools/filesystem.rs`
**Что делает:** Читает UTF-8 файл внутри workspace через ревизионно-безопасную границу и возвращает окно строк с номерами, полный SHA-256, ревизию и namespace. Окно задаётся 1-based `offset` (по умолчанию 1) и `limit` (по умолчанию 200, максимум 2000).

**Регистрация (константы и запись в registry):**

`crates/tool-runtime/src/tools/filesystem.rs:7-14`
```rust
/// Registry identifier for the workspace text-file reader.
pub const NAME: &str = "read";
/// Short user-facing summary shown in tool catalogs.
pub const DESCRIPTION: &str = "Read a UTF-8 text file from the workspace";
/// Permission required before the tool can read workspace files.
pub const PERMISSIONS: &[Permission] = &[Permission::FilesystemRead];
/// Default execution deadline for one read request.
pub const TIMEOUT: Duration = Duration::from_secs(10);
```

`crates/tool-runtime/src/registry.rs:407-412`
```rust
        registry.register(ToolDefinition {
            name: tools::filesystem::NAME,
            description: tools::filesystem::DESCRIPTION,
            permissions: tools::filesystem::PERMISSIONS,
            timeout: tools::filesystem::TIMEOUT,
        });
```

`crates/tool-runtime/src/registry.rs:1306` (диспетчеризация)
```rust
            tools::filesystem::NAME => tools::filesystem::execute(ctx, input).await,
```

**Схема аргументов:**

`crates/tool-runtime/src/tools/filesystem.rs:16-28`
```rust
#[derive(Debug, Deserialize)]
struct Input {
    path: String,
    /// 1-based first line to return.
    #[serde(default, deserialize_with = "super::deserialize_optional_usize")]
    offset: Option<usize>,
    /// Maximum number of lines to return.
    #[serde(default, deserialize_with = "super::deserialize_optional_usize")]
    limit: Option<usize>,
}

const DEFAULT_LINE_LIMIT: usize = 200;
const MAX_LINE_LIMIT: usize = 2_000;
```

`crates/tool-runtime/src/manifest.rs:154-157`
```rust
        "read" => object(
            serde_json::json!({"path":string("Workspace-relative file path"),"offset":{"type":"integer","minimum":1,"description":"1-based first line to return (default 1)"},"limit":{"type":"integer","minimum":1,"maximum":2000,"description":"Maximum lines to return (default 200)"}}),
            &["path"],
        ),
```

`crates/tool-runtime/src/tools/mod.rs:81-99` (мягкий парсинг числа строки/строки-числа)
```rust
pub(crate) fn deserialize_optional_usize<'de, D>(deserializer: D) -> Result<Option<usize>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    use serde::Deserialize;
    let Some(value) = Option::<UsizeOrString>::deserialize(deserializer)? else {
        return Ok(None);
    };
    match value {
        UsizeOrString::Num(number) => Ok(Some(number)),
        UsizeOrString::Text(text) => {
            let trimmed = text.trim();
            if trimmed.is_empty() {
                return Ok(None);
            }
            trimmed.parse::<usize>().map(Some).map_err(|_| {
                serde::de::Error::invalid_value(
                    serde::de::Unexpected::Str(&text),
                    &"a non-negative integer",
                )
            })
        }
    }
}
```

**Валидация аргументов:**

`crates/tool-runtime/src/tools/filesystem.rs:43-46`
```rust
    let input: Input = serde_json::from_value(input).map_err(|error| ToolError::InvalidInput {
        tool: NAME.to_string(),
        message: error.to_string(),
    })?;
```

`crates/tool-runtime/src/tools/filesystem.rs:61-72`
```rust
    let offset = input.offset.unwrap_or(1);
    if offset == 0 {
        return Err(ToolError::InvalidInput {
            tool: NAME.to_string(),
            message: "offset must be at least 1".to_string(),
        });
    }
    let limit = input
        .limit
        .unwrap_or(DEFAULT_LINE_LIMIT)
        .clamp(1, MAX_LINE_LIMIT);
    let window = line_window(&content, offset, limit);
```

**Исполнение:**

`crates/tool-runtime/src/tools/filesystem.rs:42-89`
```rust
pub async fn execute(ctx: &ToolContext, input: Value) -> Result<ToolResult, ToolError> {
    let input: Input = serde_json::from_value(input).map_err(|error| ToolError::InvalidInput {
        tool: NAME.to_string(),
        message: error.to_string(),
    })?;

    let (file_ref, content) = crate::revision_safe_workspace_files::read_preview(ctx, &input.path)
        .await
        .map_err(|error| {
            if matches!(error, crate::revision_safe_workspace_files::RevisionError::Io(ref io) if io.kind() == std::io::ErrorKind::NotFound) {
                return ToolError::NotFound { tool: NAME.into(), path: input.path.clone(), hint: String::new() };
            }
            crate::revision_safe_workspace_files::permission(
                error,
                NAME,
                Permission::FilesystemRead,
            )
        })?;

    let offset = input.offset.unwrap_or(1);
    if offset == 0 {
        return Err(ToolError::InvalidInput {
            tool: NAME.to_string(),
            message: "offset must be at least 1".to_string(),
        });
    }
    let limit = input
        .limit
        .unwrap_or(DEFAULT_LINE_LIMIT)
        .clamp(1, MAX_LINE_LIMIT);
    let window = line_window(&content, offset, limit);
    let display = window.text.clone();
    Ok(ToolResult {
        output: display.clone(),
        structured: json!({
            "path": input.path,
            "bytes": content.len(),
            "content_hash": file_ref.content_hash,
            "revision": file_ref.revision,
            "namespace": file_ref.namespace.as_str(),
            "preview": display,
            "start_line": window.start_line,
            "end_line": window.end_line,
            "total_lines": window.total_lines,
            "truncated": window.truncated,
        }),
    })
}
```

`crates/tool-runtime/src/tools/filesystem.rs:91-125` (формирование окна строк)
```rust
struct LineWindow {
    text: String,
    start_line: usize,
    end_line: usize,
    total_lines: usize,
    truncated: bool,
}

fn line_window(content: &str, offset: usize, limit: usize) -> LineWindow {
    let total_lines = content.lines().count();
    let mut text = String::new();
    let mut end_line = 0;
    for (index, line) in content.lines().enumerate().skip(offset - 1).take(limit) {
        if end_line != 0 {
            text.push('\n');
        }
        let line_no = index + 1;
        text.push_str(&format!("{line_no}: {line}"));
        end_line = line_no;
    }
    let truncated = end_line != 0 && end_line < total_lines;
    if truncated {
        text.push_str(&format!(
            "\n... [lines {offset}-{end_line} of {total_lines}; continue with offset={}]",
            end_line + 1
        ));
    }
    LineWindow {
        text,
        start_line: if end_line == 0 { 0 } else { offset },
        end_line,
        total_lines,
        truncated,
    }
}
```

**Ошибки и таймауты:** `TIMEOUT = 10s`; `NotFound` из `ErrorKind::NotFound`, остальные `RevisionError` переводятся `permission()` (см. ниже), timeout навешивает registry (`tokio::time::timeout(definition.timeout, execution)` → `ToolError::TimedOut`).

`crates/tool-runtime/src/revision_safe_workspace_files.rs:392-403`
```rust
/// Maps a revision-boundary error to the public tool error contract.
pub fn permission(error: RevisionError, tool: &str, permission: Permission) -> ToolError {
    match error {
        RevisionError::Escape => ToolError::WorkspaceBoundaryDenied(permission),
        RevisionError::Io(e) if e.kind() == std::io::ErrorKind::NotFound => ToolError::NotFound {
            tool: tool.into(),
            path: String::new(),
            hint: String::new(),
        },
        other => ToolError::Execution(other.to_string()),
    }
}
```

**Sandbox / ограничения путей / whitelist:** используется `revision_safe_workspace_files::resolve` (namespace `workspace|uploads|outputs|scratch`, запрет `..`/абсолютных путей/префиксов, запрет симлинка в конечном компоненте), а не `ctx.sandbox()`. Лимит чтения — `MAX_PREVIEW_FILE_BYTES = 64 MiB` (`read_preview`), каталог → `RevisionError::NotAFile`.

`crates/tool-runtime/src/revision_safe_workspace_files.rs:126-190`
```rust
fn resolve(
    ctx: &ToolContext,
    logical: &str,
    write: bool,
) -> Result<(Namespace, String, PathBuf), RevisionError> {
    let (namespace, relative) = parse_logical_path(logical)?;
    let relative_path = Path::new(&relative);
    if relative_path.components().any(|c| {
        matches!(
            c,
            std::path::Component::ParentDir
                | std::path::Component::RootDir
                | std::path::Component::Prefix(_)
        )
    }) {
        return Err(RevisionError::Escape);
    }
    let root = namespace.root(&ctx.workspace_root, ctx.task_id);
    if write {
        std::fs::create_dir_all(&root).map_err(RevisionError::Io)?;
    }
    if relative_path
        .components()
        .all(|c| matches!(c, std::path::Component::CurDir))
    {
        if !write {
            reject_symlink(&root)?;
        }
        let canonical_root = root.canonicalize()?;
        return Ok((namespace, ".".to_owned(), canonical_root));
    }
    let candidate = root.join(relative_path);
    let parent = candidate.parent().ok_or(RevisionError::InvalidPath)?;
    let existing_parent = if write {
        let mut current = parent;
        while !current.exists() {
            current = current.parent().ok_or(RevisionError::Escape)?;
        }
        current
    } else {
        parent
    };
    let canonical_parent = existing_parent.canonicalize()?;
    let canonical_root = root.canonicalize().unwrap_or(root.clone());
    if !canonical_parent.starts_with(&canonical_root) {
        return Err(RevisionError::Escape);
    }
    if !write {
        reject_symlink(&candidate)?;
    }
    let resolved = if write {
        let suffix = parent
            .strip_prefix(existing_parent)
            .map_err(|_| RevisionError::Escape)?;
        canonical_parent
            .join(suffix)
            .join(candidate.file_name().ok_or(RevisionError::InvalidPath)?)
    } else {
        candidate.canonicalize()?
    };
    if !resolved.starts_with(&canonical_root) {
        return Err(RevisionError::Escape);
    }
    Ok((namespace, relative.to_owned(), resolved))
}
```

`crates/tool-runtime/src/revision_safe_workspace_files.rs:201-208`
```rust
pub(crate) fn reject_symlink(path: &Path) -> Result<(), RevisionError> {
    match std::fs::symlink_metadata(path) {
        Ok(metadata) if metadata.file_type().is_symlink() => Err(RevisionError::Escape),
        Ok(_) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(RevisionError::Io(error)),
    }
}
```

**ОС:** Windows/Linux/macOS — код платформонезависимый (`tokio::fs`, `Path::components`), unix-специфики в `read` нет.

#### `read_many`
**Файл:** `crates/tool-runtime/src/tools/filesystem_many.rs`
**Что делает:** Читает от 1 до 16 файлов за один вызов, каждый элемент отдаёт в `read` (тот же sandbox, права, хэш и правила окна строк). Порядок результатов совпадает с порядком запроса, весь ответ ограничен 64 KiB, не влезший контент обрезается с флагом `truncated`.

**Регистрация (константы и запись в registry):**

`crates/tool-runtime/src/tools/filesystem_many.rs:6-19`
```rust
/// Registry identifier for the bounded multi-file workspace reader.
pub const NAME: &str = "read_many";
/// Short user-facing summary shown in tool catalogs.
pub const DESCRIPTION: &str = "Read multiple UTF-8 workspace files or line ranges in one call";
/// Permission required before the tool can read workspace files.
pub const PERMISSIONS: &[evohime_permissions::Permission] =
    &[evohime_permissions::Permission::FilesystemRead];
/// Default execution deadline for one batch read request.
pub const TIMEOUT: Duration = Duration::from_secs(30);
/// Maximum encoded size of the complete structured batch response.
pub const MAX_RESPONSE_BYTES: usize = 64 * 1024;
const MAX_FILES: usize = 16;
const MAX_PATH_BYTES: usize = 256;
const MAX_ERROR_CHARS: usize = 128;
```

`crates/tool-runtime/src/registry.rs:413-418`
```rust
        registry.register(ToolDefinition {
            name: tools::filesystem_many::NAME,
            description: tools::filesystem_many::DESCRIPTION,
            permissions: tools::filesystem_many::PERMISSIONS,
            timeout: tools::filesystem_many::TIMEOUT,
        });
```

`crates/tool-runtime/src/registry.rs:1307` (диспетчеризация, передаётся сам registry для проверки прав по каждому пути)
```rust
            tools::filesystem_many::NAME => tools::filesystem_many::execute(ctx, input, self).await,
```

**Схема аргументов:**

`crates/tool-runtime/src/tools/filesystem_many.rs:21-35`
```rust
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Input {
    files: Vec<FileRequest>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct FileRequest {
    path: String,
    #[serde(default, deserialize_with = "super::deserialize_optional_usize")]
    offset: Option<usize>,
    #[serde(default, deserialize_with = "super::deserialize_optional_usize")]
    limit: Option<usize>,
}
```

`crates/tool-runtime/src/manifest.rs:158-178`
```rust
        "read_many" => object(
            serde_json::json!({
                "files": {
                    "type": "array",
                    "minItems": 1,
                    "maxItems": 16,
                    "description": "Workspace-relative files to read in request order",
                    "items": {
                        "type": "object",
                        "properties": {
                            "path": string("Workspace-relative file path"),
                            "offset": {"type":"integer","minimum":1,"description":"1-based first line to return (default 1)"},
                            "limit": {"type":"integer","minimum":1,"maximum":2000,"description":"Maximum lines to return (default 200)"}
                        },
                        "required": ["path"],
                        "additionalProperties": false
                    }
                }
            }),
            &["files"],
        ),
```

**Валидация аргументов:**

`crates/tool-runtime/src/tools/filesystem_many.rs:54-73`
```rust
    let input: Input = serde_json::from_value(input).map_err(|error| ToolError::InvalidInput {
        tool: NAME.to_string(),
        message: error.to_string(),
    })?;
    if input.files.is_empty() || input.files.len() > MAX_FILES {
        return Err(ToolError::InvalidInput {
            tool: NAME.to_string(),
            message: format!("files must contain between 1 and {MAX_FILES} entries"),
        });
    }
    if input
        .files
        .iter()
        .any(|file| file.path.len() > MAX_PATH_BYTES)
    {
        return Err(ToolError::InvalidInput {
            tool: NAME.to_string(),
            message: format!("path exceeds {MAX_PATH_BYTES} UTF-8 bytes"),
        });
    }
```

**Исполнение:**

`crates/tool-runtime/src/tools/filesystem_many.rs:49-184`
```rust
pub async fn execute(
    ctx: &ToolContext,
    input: Value,
    registry: &crate::ToolRegistry,
) -> Result<ToolResult, ToolError> {
    let input: Input = serde_json::from_value(input).map_err(|error| ToolError::InvalidInput {
        tool: NAME.to_string(),
        message: error.to_string(),
    })?;
    if input.files.is_empty() || input.files.len() > MAX_FILES {
        return Err(ToolError::InvalidInput {
            tool: NAME.to_string(),
            message: format!("files must contain between 1 and {MAX_FILES} entries"),
        });
    }
    if input
        .files
        .iter()
        .any(|file| file.path.len() > MAX_PATH_BYTES)
    {
        return Err(ToolError::InvalidInput {
            tool: NAME.to_string(),
            message: format!("path exceeds {MAX_PATH_BYTES} UTF-8 bytes"),
        });
    }

    let mut results = Vec::with_capacity(input.files.len());
    let mut contents = Vec::with_capacity(input.files.len());
    for file in input.files {
        let file_input = json!({"path": file.path, "offset": file.offset, "limit": file.limit});
        let sandbox = match ctx.sandbox() {
            Ok(sandbox) => sandbox,
            Err(error) => {
                results
                    .push(json!({"path": file.path, "error": bounded_error(&error.to_string())}));
                contents.push(None);
                continue;
            }
        };
        let read = match sandbox.resolve_existing_for_tool(&file.path, NAME) {
            Ok(resolved) => {
                let subject = resolved.to_string_lossy().replace('\\', "/");
                let scope = file.path.replace('\\', "/");
                let check = evohime_permissions::PermissionCheck {
                    session_id: ctx.session_id,
                    path: Some(scope.as_str()),
                    command: None,
                };
                let decision = registry
                    .permissions()
                    .check_scoped_with_subject(
                        evohime_permissions::Permission::FilesystemRead,
                        &check,
                        &subject,
                    )
                    .await;
                match decision {
                    // The encompassing read_many call has already passed the
                    // normal approval gate; retain hard per-path denials here.
                    evohime_permissions::PermissionDecision::Allowed
                    | evohime_permissions::PermissionDecision::NeedsApproval => {
                        crate::tools::filesystem::execute(ctx, file_input).await
                    }
                    evohime_permissions::PermissionDecision::Denied => {
                        Err(ToolError::PermissionDenied(
                            evohime_permissions::Permission::FilesystemRead,
                        ))
                    }
                }
            }
            Err(error) => Err(error),
        };

        let (result, content) = match read {
            Ok(read) => {
                let source = read.structured["preview"].as_str().unwrap_or_default();
                let line_truncated = read.structured["truncated"].as_bool().unwrap_or(false);
                (
                    json!({
                        "path": file.path,
                        "range": {
                            "start_line": read.structured["start_line"],
                            "end_line": read.structured["end_line"],
                        },
                        "content_hash": read.structured["content_hash"],
                        "content": "",
                        "total_lines": read.structured["total_lines"],
                        "truncated": line_truncated,
                    }),
                    Some((source.to_owned(), line_truncated)),
                )
            }
            Err(error) => (
                json!({"path": file.path, "error": bounded_error(&error.to_string())}),
                None,
            ),
        };
        results.push(result);
        contents.push(content);
    }

    // Reserve all result metadata first, then allocate the shared content
    // budget in request order. Later item metadata is therefore never lost
    // merely because the first file was large.
    for index in 0..results.len() {
        let Some((source, line_truncated)) = contents[index].as_ref() else {
            continue;
        };
        let mut low = 0usize;
        let mut high = source.len();
        while low < high {
            let target = low + (high - low).div_ceil(2);
            let prefix_end = utf8_prefix_end(source, target);
            results[index]["content"] = Value::String(source[..prefix_end].to_owned());
            results[index]["truncated"] = Value::Bool(*line_truncated || prefix_end < source.len());
            if encoded_response_size(&results) <= MAX_RESPONSE_BYTES {
                low = target;
            } else {
                high = target - 1;
            }
        }
        let prefix_end = utf8_prefix_end(source, low);
        results[index]["content"] = Value::String(source[..prefix_end].to_owned());
        results[index]["truncated"] = Value::Bool(*line_truncated || prefix_end < source.len());
    }

    let batch_truncated = results_truncated(&results);
    let result_count = results.len();
    let structured = json!({
        "results": results,
        "truncated": batch_truncated,
        "max_response_bytes": MAX_RESPONSE_BYTES,
    });
    let output = format!("Read {result_count} workspace file(s)");
    Ok(ToolResult { output, structured })
}
```

`crates/tool-runtime/src/tools/filesystem_many.rs:186-219` (бюджет ответа и обрезка)
```rust
fn encoded_response_size(results: &[Value]) -> usize {
    let response = json!({
        "results": results,
        // Reserve the longer representation so setting this flag at the end
        // cannot push an otherwise full response over its byte budget.
        "truncated": true,
        "max_response_bytes": MAX_RESPONSE_BYTES,
    });
    serde_json::to_vec(&response)
        .map(|bytes| bytes.len())
        .unwrap_or(usize::MAX)
}

fn results_truncated(results: &[Value]) -> bool {
    results
        .iter()
        .any(|result| result.get("truncated").and_then(Value::as_bool) == Some(true))
}

fn bounded_error(message: &str) -> String {
    let mut bounded = message.chars().take(MAX_ERROR_CHARS).collect::<String>();
    if message.chars().count() > MAX_ERROR_CHARS {
        bounded.push('…');
    }
    bounded
}

fn utf8_prefix_end(text: &str, max_bytes: usize) -> usize {
    let mut end = max_bytes.min(text.len());
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    end
}
```

**Ошибки и таймауты:** `TIMEOUT = 30s`. Ошибки формы батча — `ToolError::InvalidInput`; ошибка отдельного файла не валит батч, а кладётся в `results[i].error` (обрезается до 128 символов + `…`); жёсткий запрет по пути — `ToolError::PermissionDenied(FilesystemRead)`. Таймаут — общая обёртка registry (`tokio::time::timeout` → `ToolError::TimedOut`).

**Sandbox / ограничения путей / whitelist:** `ctx.sandbox()` (см. `ToolContext::sandbox` ниже), `resolve_existing_for_tool`, затем `registry.permissions().check_scoped_with_subject(FilesystemRead, &check, &subject)`; сам контент читается через `read` с ревизионной границей.

`crates/tool-runtime/src/registry.rs:110-114`
```rust
impl ToolContext {
    /// Creates the filesystem sandbox rooted at this context's workspace.
    pub fn sandbox(&self) -> Result<crate::WorkspaceSandbox, ToolError> {
        crate::WorkspaceSandbox::new(&self.workspace_root)
    }
```

**ОС:** Windows/Linux/macOS — платформонезависимый код; `\\` в путях нормализуется в `/` для scope/subject.

#### `file_delete`
**Файл:** `crates/tool-runtime/src/tools/filesystem_advanced.rs`
**Что делает:** Удаляет файл после сверки `expected_hash` либо каталог при `recursive=true`. Требует approval на `FilesystemWrite` (политика registry).

**Регистрация (константы и запись в registry):**

`crates/tool-runtime/src/tools/filesystem_advanced.rs:13-29`
```rust
/// Registry identifier for sandboxed workspace deletion.
pub const DELETE_NAME: &str = "file_delete";
/// Catalog summary for deletion; callers must obtain the configured approval.
pub const DELETE_DESCRIPTION: &str =
    "Delete a workspace file (requires expected_hash) or directory (requires recursive=true); confirmation required";
/// Permission required to delete workspace entries.
pub const DELETE_PERMISSIONS: &[Permission] = &[Permission::FilesystemWrite];
/// Maximum runtime for one delete operation.
pub const DELETE_TIMEOUT: Duration = Duration::from_secs(10);

#[derive(Debug, Deserialize)]
struct DeleteInput {
    path: String,
    #[serde(default)]
    recursive: bool,
    expected_hash: Option<String>,
}
```

`crates/tool-runtime/src/registry.rs:776-782`
```rust
        // ======== Advanced Filesystem Operations ========
        registry.register(ToolDefinition {
            name: tools::filesystem_advanced::DELETE_NAME,
            description: tools::filesystem_advanced::DELETE_DESCRIPTION,
            permissions: tools::filesystem_advanced::DELETE_PERMISSIONS,
            timeout: tools::filesystem_advanced::DELETE_TIMEOUT,
        });
```

`crates/tool-runtime/src/registry.rs:1419-1421`
```rust
            tools::filesystem_advanced::DELETE_NAME => {
                tools::filesystem_advanced::delete(ctx, input).await
            }
```

**Схема аргументов:**

`crates/tool-runtime/src/manifest.rs:197-213`
```rust
        "file_delete" => serde_json::json!({
            "type": "object",
            "properties": {
                "path": string("Logical namespace/path"),
                "recursive": {
                    "type": "boolean",
                    "description": "Required (true) when deleting a directory; omit or false for files"
                },
                "expected_hash": string("Required when deleting a file (SHA-256 content_hash from read); omit when deleting a directory")
            },
            "required": ["path"],
            "anyOf": [
                {"required": ["expected_hash"]},
                {"required": ["recursive"]}
            ],
            "additionalProperties": false
        }),
```

**Валидация аргументов:**

`crates/tool-runtime/src/tools/filesystem_advanced.rs:41-44`
```rust
    let opts: DeleteInput = serde_json::from_value(input).map_err(|e| ToolError::InvalidInput {
        tool: DELETE_NAME.to_string(),
        message: e.to_string(),
    })?;
```

`crates/tool-runtime/src/revision_safe_workspace_files.rs:303-331` (каталог требует `recursive`, файл — `expected_hash`)
```rust
/// Deletes a file after its digest is checked or a directory when `recursive` is true.
pub async fn delete(
    ctx: &ToolContext,
    logical: &str,
    expected_hash: Option<&str>,
    recursive: bool,
) -> Result<(Namespace, String, bool), RevisionError> {
    let (namespace, path, resolved) = resolve(ctx, logical, false)?;
    let metadata = fs::metadata(&resolved).await?;
    let is_dir = metadata.is_dir();
    if is_dir {
        if !recursive {
            return Err(RevisionError::InvalidPath);
        }
        fs::remove_dir_all(&resolved).await?;
    } else {
        let current = read_bounded(&resolved).await?;
        let observed = hex::encode(Sha256::digest(&current));
        let expected = expected_hash.ok_or(RevisionError::MissingPrecondition)?;
        if expected != observed {
            return Err(RevisionError::Stale {
                expected: expected.into(),
                observed,
            });
        }
        fs::remove_file(&resolved).await?;
    }
    Ok((namespace, path, is_dir))
}
```

**Исполнение:**

`crates/tool-runtime/src/tools/filesystem_advanced.rs:40-81`
```rust
pub async fn delete(ctx: &ToolContext, input: Value) -> Result<ToolResult, ToolError> {
    let opts: DeleteInput = serde_json::from_value(input).map_err(|e| ToolError::InvalidInput {
        tool: DELETE_NAME.to_string(),
        message: e.to_string(),
    })?;

    let (_, path, is_dir) = crate::revision_safe_workspace_files::delete(
        ctx,
        &opts.path,
        opts.expected_hash.as_deref(),
        opts.recursive,
    )
    .await
    .map_err(|e| {
        crate::revision_safe_workspace_files::permission(
            e,
            DELETE_NAME,
            Permission::FilesystemWrite,
        )
    })?;

    if is_dir {
        Ok(ToolResult {
            output: format!("Directory '{}' deleted recursively", path),
            structured: json!({
                "path": path,
                "type": "directory",
                "recursive": true,
                "change_set": {"status": "observed", "path": path}
            }),
        })
    } else {
        Ok(ToolResult {
            output: format!("File '{}' deleted", path),
            structured: json!({
                "path": path,
                "type": "file",
                "change_set": {"status": "observed", "path": path}
            }),
        })
    }
}
```

**Ошибки и таймауты:** `DELETE_TIMEOUT = 10s`. Маппинг через `permission(e, DELETE_NAME, Permission::FilesystemWrite)`: `Escape` → `WorkspaceBoundaryDenied`, `Io(NotFound)` → `NotFound`, всё остальное (`Stale`, `MissingPrecondition`, `InvalidPath`, `TooLarge`, `Immutable`) → `ToolError::Execution(text)`. Например, каталог без `recursive=true` даёт `Execution("invalid revision-safe workspace path")`. Таймаут — общая обёртка registry.

**Sandbox / ограничения путей / whitelist:** ревизионная граница `resolve(ctx, logical, false)` — namespace-префикс, запрет `..`/абсолютных путей/префиксов, `reject_symlink` на конечном компоненте. `ctx.sandbox()` не используется.

**ОС:** Windows/Linux/macOS — `tokio::fs::remove_dir_all/remove_file`, платформонезависимо.

#### `file_move`
**Файл:** `crates/tool-runtime/src/tools/filesystem_advanced.rs`
**Что делает:** Перемещает или переименовывает файл/каталог. Для файла требуется `expected_hash`, целевой путь не должен существовать.

**Регистрация (константы и запись в registry):**

`crates/tool-runtime/src/tools/filesystem_advanced.rs:87-103`
```rust
/// Registry identifier for sandboxed file or directory moves.
pub const MOVE_NAME: &str = "file_move";
/// Catalog summary for moving or renaming a workspace entry.
pub const MOVE_DESCRIPTION: &str =
    "Move or rename a workspace file (requires expected_hash) or directory";
/// Permission required to move workspace entries.
pub const MOVE_PERMISSIONS: &[Permission] = &[Permission::FilesystemWrite];
/// Maximum runtime for one move operation.
pub const MOVE_TIMEOUT: Duration = Duration::from_secs(10);

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct MoveInput {
    from: String,
    to: String,
    expected_hash: Option<String>,
}
```

`crates/tool-runtime/src/registry.rs:801-806`
```rust
        registry.register(ToolDefinition {
            name: tools::filesystem_advanced::MOVE_NAME,
            description: tools::filesystem_advanced::MOVE_DESCRIPTION,
            permissions: tools::filesystem_advanced::MOVE_PERMISSIONS,
            timeout: tools::filesystem_advanced::MOVE_TIMEOUT,
        });
```

`crates/tool-runtime/src/registry.rs:1425-1427`
```rust
            tools::filesystem_advanced::MOVE_NAME => {
                tools::filesystem_advanced::move_file(ctx, input).await
            }
```

**Схема аргументов:**

`crates/tool-runtime/src/manifest.rs:226-233`
```rust
        "file_move" => object(
            serde_json::json!({
                "from": string("Logical namespace/path"),
                "to": string("Logical namespace/path"),
                "expected_hash": string("Required when moving a file (SHA-256 content_hash from read); omit when moving a directory")
            }),
            &["from", "to"],
        ),
```

**Валидация аргументов:**

`crates/tool-runtime/src/tools/filesystem_advanced.rs:112-115` — `deny_unknown_fields` отсекает лишние поля (тест `move_file_rejects_unsupported_recursive_flag` подтверждает отказ на `recursive`).
```rust
    let opts: MoveInput = serde_json::from_value(input).map_err(|e| ToolError::InvalidInput {
        tool: MOVE_NAME.to_string(),
        message: e.to_string(),
    })?;
```

`crates/tool-runtime/src/revision_safe_workspace_files.rs:333-366` (прекондишн по хэшу и запрет перезаписи цели)
```rust
/// Moves a file or directory between logical namespaces after revision checking.
pub async fn move_file(
    ctx: &ToolContext,
    from: &str,
    to: &str,
    expected_hash: Option<&str>,
) -> Result<(Namespace, String, Namespace, String), RevisionError> {
    let (source_namespace, source_path, source) = resolve(ctx, from, false)?;
    let (destination_namespace, destination_path, destination) = resolve(ctx, to, true)?;
    if source.is_file() {
        let current = read_bounded(&source).await?;
        let observed = hex::encode(Sha256::digest(&current));
        let expected = expected_hash.ok_or(RevisionError::MissingPrecondition)?;
        if expected != observed {
            return Err(RevisionError::Stale {
                expected: expected.into(),
                observed,
            });
        }
    }
    if fs::try_exists(&destination).await? {
        return Err(RevisionError::InvalidPath);
    }
    if let Some(parent) = destination.parent() {
        fs::create_dir_all(parent).await?;
    }
    fs::rename(source, destination).await?;
    Ok((
        source_namespace,
        source_path,
        destination_namespace,
        destination_path,
    ))
}
```

**Исполнение:**

`crates/tool-runtime/src/tools/filesystem_advanced.rs:111-136`
```rust
pub async fn move_file(ctx: &ToolContext, input: Value) -> Result<ToolResult, ToolError> {
    let opts: MoveInput = serde_json::from_value(input).map_err(|e| ToolError::InvalidInput {
        tool: MOVE_NAME.to_string(),
        message: e.to_string(),
    })?;

    let (_, from, _, to) = crate::revision_safe_workspace_files::move_file(
        ctx,
        &opts.from,
        &opts.to,
        opts.expected_hash.as_deref(),
    )
    .await
    .map_err(|e| {
        crate::revision_safe_workspace_files::permission(e, MOVE_NAME, Permission::FilesystemWrite)
    })?;

    Ok(ToolResult {
        output: format!("Moved '{}' to '{}'", from, to),
        structured: json!({
            "from": opts.from,
            "to": opts.to,
            "change_set": {"status": "observed", "from": from, "to": to}
        }),
    })
}
```

**Ошибки и таймауты:** `MOVE_TIMEOUT = 10s`. `MissingPrecondition`/`Stale`/`InvalidPath` (цель уже существует) → `ToolError::Execution`; `Escape` → `WorkspaceBoundaryDenied`; `Io(NotFound)` → `NotFound`. Таймаут — общая обёртка registry.

**Sandbox / ограничения путей / whitelist:** источник `resolve(..., false)`, цель `resolve(..., true)` — обе внутри своего namespace, запрет `..`/абсолютных путей, симлинк на конечном компоненте даёт `Escape`. Для policy-subject в registry берётся `from` (`registry.rs:1732-1739`).

**ОС:** Windows/Linux/macOS — `tokio::fs::rename`, платформонезависимо.

#### `file_copy`
**Файл:** `crates/tool-runtime/src/tools/filesystem_advanced.rs`
**Что делает:** Копирует файл (обязателен `expected_hash` источника) или каталог целиком при `recursive=true`. Симлинки в дереве и на концах путей отклоняются, а не разыменовываются.

**Регистрация (константы и запись в registry):**

`crates/tool-runtime/src/tools/filesystem_advanced.rs:142-159`
```rust
/// Registry identifier for workspace copying.
pub const COPY_NAME: &str = "file_copy";
/// Catalog summary for copying workspace files or directories.
pub const COPY_DESCRIPTION: &str =
    "Copy a workspace file (requires expected_hash) or directory (requires recursive=true)";
/// Permission required to create copied workspace content.
pub const COPY_PERMISSIONS: &[Permission] = &[Permission::FilesystemWrite];
/// Maximum runtime for one copy operation.
pub const COPY_TIMEOUT: Duration = Duration::from_secs(15);

#[derive(Debug, Deserialize)]
struct CopyInput {
    from: String,
    to: String,
    #[serde(default)]
    recursive: bool,
    expected_hash: Option<String>,
}
```

`crates/tool-runtime/src/registry.rs:807-812`
```rust
        registry.register(ToolDefinition {
            name: tools::filesystem_advanced::COPY_NAME,
            description: tools::filesystem_advanced::COPY_DESCRIPTION,
            permissions: tools::filesystem_advanced::COPY_PERMISSIONS,
            timeout: tools::filesystem_advanced::COPY_TIMEOUT,
        });
```

`crates/tool-runtime/src/registry.rs:1428-1430`
```rust
            tools::filesystem_advanced::COPY_NAME => {
                tools::filesystem_advanced::copy(ctx, input).await
            }
```

**Схема аргументов:**

`crates/tool-runtime/src/manifest.rs:234-251`
```rust
        "file_copy" => serde_json::json!({
            "type": "object",
            "properties": {
                "from": string("Logical namespace/path"),
                "to": string("Logical namespace/path"),
                "recursive": {
                    "type": "boolean",
                    "description": "Required (true) when copying a directory; omit or false for files"
                },
                "expected_hash": string("Required when copying a file (SHA-256 content_hash from read); omit when copying a directory")
            },
            "required": ["from", "to"],
            "anyOf": [
                {"required": ["expected_hash"]},
                {"required": ["recursive"]}
            ],
            "additionalProperties": false
        }),
```

**Валидация аргументов:**

`crates/tool-runtime/src/tools/filesystem_advanced.rs:193-220` (файл без хэша и каталог без `recursive` отклоняются)
```rust
    if source.is_file() {
        crate::revision_safe_workspace_files::assert_precondition(
            ctx,
            &opts.from,
            opts.expected_hash
                .as_deref()
                .ok_or_else(|| ToolError::InvalidInput {
                    tool: COPY_NAME.to_string(),
                    message: "expected_hash is required for file copy".to_string(),
                })?,
        )
        .await
        .map_err(|e| {
            crate::revision_safe_workspace_files::permission(
                e,
                COPY_NAME,
                Permission::FilesystemWrite,
            )
        })?;
    }

    if source.is_dir() {
        if !opts.recursive {
            return Err(ToolError::InvalidInput {
                tool: COPY_NAME.to_string(),
                message: "use recursive=true to copy directories".to_string(),
            });
        }
```

**Исполнение:**

`crates/tool-runtime/src/tools/filesystem_advanced.rs:170-239`
```rust
pub async fn copy(ctx: &ToolContext, input: Value) -> Result<ToolResult, ToolError> {
    let opts: CopyInput = serde_json::from_value(input).map_err(|e| ToolError::InvalidInput {
        tool: COPY_NAME.to_string(),
        message: e.to_string(),
    })?;

    let (_, _, source) = crate::revision_safe_workspace_files::resolve_logical(
        ctx, &opts.from, true,
    )
    .map_err(|e| {
        crate::revision_safe_workspace_files::permission(e, COPY_NAME, Permission::FilesystemWrite)
    })?;
    let (_, _, dest) = crate::revision_safe_workspace_files::resolve_logical(ctx, &opts.to, true)
        .map_err(|e| {
        crate::revision_safe_workspace_files::permission(e, COPY_NAME, Permission::FilesystemWrite)
    })?;
    crate::revision_safe_workspace_files::reject_symlink(&dest).map_err(|e| {
        crate::revision_safe_workspace_files::permission(e, COPY_NAME, Permission::FilesystemWrite)
    })?;
    crate::revision_safe_workspace_files::reject_symlink(&source).map_err(|e| {
        crate::revision_safe_workspace_files::permission(e, COPY_NAME, Permission::FilesystemWrite)
    })?;

    if source.is_file() {
        crate::revision_safe_workspace_files::assert_precondition(
            ctx,
            &opts.from,
            opts.expected_hash
                .as_deref()
                .ok_or_else(|| ToolError::InvalidInput {
                    tool: COPY_NAME.to_string(),
                    message: "expected_hash is required for file copy".to_string(),
                })?,
        )
        .await
        .map_err(|e| {
            crate::revision_safe_workspace_files::permission(
                e,
                COPY_NAME,
                Permission::FilesystemWrite,
            )
        })?;
    }

    if source.is_dir() {
        if !opts.recursive {
            return Err(ToolError::InvalidInput {
                tool: COPY_NAME.to_string(),
                message: "use recursive=true to copy directories".to_string(),
            });
        }
        copy_dir_recursive(&source, &dest)
            .await
            .map_err(|e| ToolError::Execution(format!("recursive copy failed: {e}")))?;
    } else {
        fs::copy(&source, &dest)
            .await
            .map_err(|e| ToolError::Execution(format!("file copy failed: {e}")))?;
    }

    Ok(ToolResult {
        output: format!("Copied '{}' to '{}'", opts.from, opts.to),
        structured: json!({
            "from": opts.from,
            "to": opts.to,
            "recursive": opts.recursive,
            "change_set": {"status": "observed", "from": opts.from, "to": opts.to}
        }),
    })
}
```

`crates/tool-runtime/src/tools/filesystem_advanced.rs:241-269`
```rust
async fn copy_dir_recursive(src: &std::path::Path, dst: &std::path::Path) -> std::io::Result<()> {
    let mut pending = vec![(src.to_path_buf(), dst.to_path_buf())];

    while let Some((source_dir, destination_dir)) = pending.pop() {
        fs::create_dir_all(&destination_dir).await?;
        let mut entries = fs::read_dir(&source_dir).await?;

        while let Some(entry) = entries.next_entry().await? {
            let path = entry.path();
            let dest_path = destination_dir.join(entry.file_name());
            let metadata = fs::symlink_metadata(&path).await?;

            if metadata.file_type().is_symlink() {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    "recursive copy does not follow symbolic links",
                ));
            }

            if metadata.is_dir() {
                pending.push((path, dest_path));
            } else {
                fs::copy(path, dest_path).await?;
            }
        }
    }

    Ok(())
}
```

**Ошибки и таймауты:** `COPY_TIMEOUT = 15s`. `ToolError::InvalidInput` для «файл без expected_hash» и «каталог без recursive»; ошибки FS — `ToolError::Execution("file copy failed: …")` / `"recursive copy failed: …"`; `Escape` (симлинк/выход из namespace) → `WorkspaceBoundaryDenied`, `Io(NotFound)` → `NotFound`, `Stale` → `Execution`. Таймаут — общая обёртка registry.

**Sandbox / ограничения путей / whitelist:** `resolve_logical(ctx, path, true)` для обоих концов + `reject_symlink` для источника и цели; внутри дерева `symlink_metadata` запрещает симлинки. Отдельного whitelist каталогов нет.

**ОС:** Windows/Linux/macOS; на unix есть отдельный тест `recursive_copy_rejects_symbolic_links` (создание симлинка требует unix API), сама логика платформонезависима.

#### `file_stat`
**Файл:** `crates/tool-runtime/src/tools/filesystem_advanced.rs`
**Что делает:** Возвращает метаданные существующего пути: тип, размер, время изменения (unix-секунды), права (только unix) и SHA-256 для файла.

**Регистрация (константы и запись в registry):**

`crates/tool-runtime/src/tools/filesystem_advanced.rs:275-288`
```rust
/// Registry identifier for workspace file metadata lookup.
pub const STAT_NAME: &str = "file_stat";
/// Catalog summary for file and directory metadata lookup.
pub const STAT_DESCRIPTION: &str =
    "Get file or directory metadata (size, modified, permissions, and SHA-256 hash for files)";
/// Permission required to inspect workspace metadata.
pub const STAT_PERMISSIONS: &[Permission] = &[Permission::FilesystemRead];
/// Maximum runtime for one metadata lookup.
pub const STAT_TIMEOUT: Duration = Duration::from_secs(5);

#[derive(Debug, Deserialize)]
struct StatInput {
    path: String,
}
```

`crates/tool-runtime/src/registry.rs:813-818`
```rust
        registry.register(ToolDefinition {
            name: tools::filesystem_advanced::STAT_NAME,
            description: tools::filesystem_advanced::STAT_DESCRIPTION,
            permissions: tools::filesystem_advanced::STAT_PERMISSIONS,
            timeout: tools::filesystem_advanced::STAT_TIMEOUT,
        });
```

`crates/tool-runtime/src/registry.rs:1431-1433`
```rust
            tools::filesystem_advanced::STAT_NAME => {
                tools::filesystem_advanced::stat(ctx, input).await
            }
```

**Схема аргументов:**

`crates/tool-runtime/src/manifest.rs:317-320`
```rust
        "file_stat" | "mkdir" => object(
            serde_json::json!({"path":string("Workspace-relative path")}),
            &["path"],
        ),
```

**Валидация аргументов:**

`crates/tool-runtime/src/tools/filesystem_advanced.rs:299-304`
```rust
    let opts: StatInput = serde_json::from_value(input).map_err(|e| ToolError::InvalidInput {
        tool: STAT_NAME.to_string(),
        message: e.to_string(),
    })?;

    let target = ctx.sandbox()?.resolve_existing(&opts.path)?;
```

**Исполнение:**

`crates/tool-runtime/src/tools/filesystem_advanced.rs:298-355`
```rust
pub async fn stat(ctx: &ToolContext, input: Value) -> Result<ToolResult, ToolError> {
    let opts: StatInput = serde_json::from_value(input).map_err(|e| ToolError::InvalidInput {
        tool: STAT_NAME.to_string(),
        message: e.to_string(),
    })?;

    let target = ctx.sandbox()?.resolve_existing(&opts.path)?;
    let metadata = fs::metadata(&target)
        .await
        .map_err(|e| ToolError::Execution(format!("stat failed: {e}")))?;

    let is_dir = metadata.is_dir();
    let is_file = metadata.is_file();
    let size = metadata.len();
    let hash = if is_file {
        let bytes = fs::read(&target)
            .await
            .map_err(|e| ToolError::Execution(format!("stat hash failed: {e}")))?;
        Some(hex::encode(Sha256::digest(bytes)))
    } else {
        None
    };
    let modified = metadata
        .modified()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_secs());

    #[cfg(unix)]
    let mode = {
        use std::os::unix::fs::PermissionsExt;
        Some(format!("{:o}", metadata.permissions().mode()))
    };

    #[cfg(not(unix))]
    let mode: Option<String> = None;

    Ok(ToolResult {
        output: format!(
            "Path: {}\nType: {}\nSize: {} bytes\nModified: {:?}\nPermissions: {:?}\nHash: {:?}",
            opts.path,
            if is_dir { "directory" } else { "file" },
            size,
            modified,
            mode,
            hash
        ),
        structured: json!({
            "path": opts.path,
            "is_directory": is_dir,
            "is_file": is_file,
            "size_bytes": size,
            "modified_timestamp": modified,
            "permissions": mode,
            "hash": hash
        }),
    })
}
```

**Ошибки и таймауты:** `STAT_TIMEOUT = 5s`. Нет пути — `NotFound` с подсказкой от sandbox; ошибки метаданных/чтения для хэша — `ToolError::Execution("stat failed: …")` / `"stat hash failed: …"`; выход за workspace — `WorkspaceBoundaryDenied(FilesystemRead)`. Таймаут — общая обёртка registry.

**Sandbox / ограничения путей / whitelist:** `ctx.sandbox()?.resolve_existing(&opts.path)` → канонизация, проверка `starts_with(root)`, при отсутствии файла — поиск уникального суффикса и `recovery_hint` со списком доступных записей. Хэширование читает файл целиком (без ограничения размера, в отличие от `read`).

**ОС:** Windows/Linux/macOS; `permissions` заполняется только на unix (`#[cfg(unix)]` → `mode` в octal), на остальных — `Option<String> = None`.

#### `mkdir`
**Файл:** `crates/tool-runtime/src/tools/filesystem_advanced.rs`
**Что делает:** Создаёт каталог вместе с отсутствующими родителями внутри workspace.

**Регистрация (константы и запись в registry):**

`crates/tool-runtime/src/tools/filesystem_advanced.rs:361-373`
```rust
/// Registry identifier for creating workspace directories.
pub const MKDIR_NAME: &str = "mkdir";
/// Catalog summary for directory creation.
pub const MKDIR_DESCRIPTION: &str = "Create a directory (with parent directories if needed)";
/// Permission required to create workspace directories.
pub const MKDIR_PERMISSIONS: &[Permission] = &[Permission::FilesystemWrite];
/// Maximum runtime for one directory-creation request.
pub const MKDIR_TIMEOUT: Duration = Duration::from_secs(5);

#[derive(Debug, Deserialize)]
struct MkdirInput {
    path: String,
}
```

`crates/tool-runtime/src/registry.rs:819-824`
```rust
        registry.register(ToolDefinition {
            name: tools::filesystem_advanced::MKDIR_NAME,
            description: tools::filesystem_advanced::MKDIR_DESCRIPTION,
            permissions: tools::filesystem_advanced::MKDIR_PERMISSIONS,
            timeout: tools::filesystem_advanced::MKDIR_TIMEOUT,
        });
```

`crates/tool-runtime/src/registry.rs:1434-1436`
```rust
            tools::filesystem_advanced::MKDIR_NAME => {
                tools::filesystem_advanced::mkdir(ctx, input).await
            }
```

**Схема аргументов:**

`crates/tool-runtime/src/manifest.rs:317-320`
```rust
        "file_stat" | "mkdir" => object(
            serde_json::json!({"path":string("Workspace-relative path")}),
            &["path"],
        ),
```

**Валидация аргументов:**

`crates/tool-runtime/src/tools/filesystem_advanced.rs:382-387`
```rust
    let opts: MkdirInput = serde_json::from_value(input).map_err(|e| ToolError::InvalidInput {
        tool: MKDIR_NAME.to_string(),
        message: e.to_string(),
    })?;

    let target = ctx.sandbox()?.resolve_for_write(&opts.path)?;
```

**Исполнение:**

`crates/tool-runtime/src/tools/filesystem_advanced.rs:381-399`
```rust
pub async fn mkdir(ctx: &ToolContext, input: Value) -> Result<ToolResult, ToolError> {
    let opts: MkdirInput = serde_json::from_value(input).map_err(|e| ToolError::InvalidInput {
        tool: MKDIR_NAME.to_string(),
        message: e.to_string(),
    })?;

    let target = ctx.sandbox()?.resolve_for_write(&opts.path)?;

    fs::create_dir_all(&target)
        .await
        .map_err(|e| ToolError::Execution(format!("mkdir failed: {e}")))?;

    Ok(ToolResult {
        output: format!("Directory '{}' created", opts.path),
        structured: json!({
            "path": opts.path
        }),
    })
}
```

**Ошибки и таймауты:** `MKDIR_TIMEOUT = 5s`. Ошибка создания — `ToolError::Execution("mkdir failed: …")`; выход за workspace — `WorkspaceBoundaryDenied(FilesystemWrite)`; некорректный/пустой путь — `InvalidInput`/`Execution` из `resolve_for_write`. Таймаут — общая обёртка registry.

**Sandbox / ограничения путей / whitelist:** `ctx.sandbox()?.resolve_for_write`: канонизируется ближайший существующий родитель, путь собирается заново и проверяется `starts_with(root)`; `..` не проходит, потому что итоговый путь не попадёт под root.

**ОС:** Windows/Linux/macOS — `tokio::fs::create_dir_all`.

#### `write`
**Файл:** `crates/tool-runtime/src/tools/write.rs`
**Что делает:** Пишет полный UTF-8 текст файла в workspace и возвращает хэш/ревизию. Перезапись существующего файла требует `expected_hash` от предыдущего `read`.

**Регистрация (константы и запись в registry):**

`crates/tool-runtime/src/tools/write.rs:7-22`
```rust
/// Stable registry identifier for workspace file writes.
pub const NAME: &str = "write";
/// User-facing description of the write operation.
pub const DESCRIPTION: &str = "Write UTF-8 text inside the workspace";
/// Permission required to modify workspace files.
pub const PERMISSIONS: &[Permission] = &[Permission::FilesystemWrite];
/// Default maximum runtime for a file write.
pub const TIMEOUT: Duration = Duration::from_secs(10);

#[derive(Deserialize)]
struct Input {
    path: String,
    content: String,
    #[serde(default)]
    expected_hash: Option<String>,
}
```

`crates/tool-runtime/src/registry.rs:440-445`
```rust
        registry.register(ToolDefinition {
            name: tools::write::NAME,
            description: tools::write::DESCRIPTION,
            permissions: tools::write::PERMISSIONS,
            timeout: tools::write::TIMEOUT,
        });
```

`crates/tool-runtime/src/registry.rs:1314`
```rust
            tools::write::NAME => tools::write::execute(ctx, input).await,
```

**Схема аргументов:**

`crates/tool-runtime/src/manifest.rs:179-186`
```rust
        "write" => object(
            serde_json::json!({
                "path": string("Logical namespace/path"),
                "content": string("Complete UTF-8 content"),
                "expected_hash": string("Required when overwriting an existing file (SHA-256 content_hash from read); omit when creating a new file")
            }),
            &["path", "content"],
        ),
```

**Валидация аргументов:**

`crates/tool-runtime/src/tools/write.rs:30-46`
```rust
    let input: Input = serde_json::from_value(value).map_err(|e| ToolError::InvalidInput {
        tool: NAME.into(),
        message: e.to_string(),
    })?;
    let existed = {
        let (_, _, resolved) =
            crate::revision_safe_workspace_files::resolve_logical(ctx, &input.path, true).map_err(
                |error| {
                    crate::revision_safe_workspace_files::permission(
                        error,
                        NAME,
                        Permission::FilesystemWrite,
                    )
                },
            )?;
        tokio::fs::try_exists(&resolved).await.unwrap_or(false)
    };
```

`crates/tool-runtime/src/revision_safe_workspace_files.rs:255-285` (лимит размера, immutable uploads, обязательный хэш при перезаписи)
```rust
pub async fn write(
    ctx: &ToolContext,
    logical: &str,
    content: &[u8],
    expected_hash: Option<&str>,
) -> Result<FileRef, RevisionError> {
    if content.len() > MAX_FILE_BYTES {
        return Err(RevisionError::TooLarge);
    }
    let (namespace, path, resolved) = resolve(ctx, logical, true)?;
    reject_symlink(&resolved)?;
    if fs::try_exists(&resolved).await? {
        if namespace == Namespace::Uploads {
            return Err(RevisionError::Immutable);
        }
        let current = read_bounded(&resolved).await?;
        let observed = hex::encode(Sha256::digest(&current));
        let expected = expected_hash.ok_or(RevisionError::MissingPrecondition)?;
        if expected != observed {
            return Err(RevisionError::Stale {
                expected: expected.into(),
                observed,
            });
        }
    }
    if let Some(parent) = resolved.parent() {
        fs::create_dir_all(parent).await?;
    }
    fs::write(resolved, content).await?;
    Ok(make_ref(namespace, path, content))
}
```

**Исполнение:**

`crates/tool-runtime/src/tools/write.rs:29-62`
```rust
pub async fn execute(ctx: &ToolContext, value: Value) -> Result<ToolResult, ToolError> {
    let input: Input = serde_json::from_value(value).map_err(|e| ToolError::InvalidInput {
        tool: NAME.into(),
        message: e.to_string(),
    })?;
    let existed = {
        let (_, _, resolved) =
            crate::revision_safe_workspace_files::resolve_logical(ctx, &input.path, true).map_err(
                |error| {
                    crate::revision_safe_workspace_files::permission(
                        error,
                        NAME,
                        Permission::FilesystemWrite,
                    )
                },
            )?;
        tokio::fs::try_exists(&resolved).await.unwrap_or(false)
    };
    let file_ref = crate::revision_safe_workspace_files::write(
        ctx,
        &input.path,
        input.content.as_bytes(),
        input.expected_hash.as_deref(),
    )
    .await
    .map_err(|error| {
        crate::revision_safe_workspace_files::permission(error, NAME, Permission::FilesystemWrite)
    })?;
    let change = if existed { "updated" } else { "created" };
    Ok(ToolResult {
        output: format!("{change} {}", input.path),
        structured: json!({"path": input.path, "bytes": input.content.len(), "change": change, "content_hash": file_ref.content_hash, "new_hash": file_ref.content_hash, "revision": file_ref.revision, "namespace": file_ref.namespace.as_str(), "change_set": {"status": "observed", "path": file_ref.path}}),
    })
}
```

**Ошибки и таймауты:** `TIMEOUT = 10s`. `RevisionError::TooLarge` (>4 MiB), `MissingPrecondition` (перезапись без хэша), `Stale` (хэш не совпал), `Immutable` (правка `uploads/`), `Escape` → `WorkspaceBoundaryDenied(FilesystemWrite)`, `Io(NotFound)` → `NotFound`, остальные → `Execution`. Таймаут — общая обёртка registry.

**Sandbox / ограничения путей / whitelist:** `revision_safe_workspace_files::write` → `resolve(ctx, logical, true)` (namespace-root, запрет `..`/абсолютных путей, `create_dir_all` для namespace-root), `reject_symlink(&resolved)`, и запись только внутрь `canonical_root`; лимит `MAX_FILE_BYTES = 4 * 1024 * 1024`. `uploads` неизменяемы.

`crates/tool-runtime/src/revision_safe_workspace_files.rs:11-14`
```rust
/// Maximum size accepted for full-content mediated file operations in bytes.
pub const MAX_FILE_BYTES: usize = 4 * 1024 * 1024;
/// Maximum size accepted by the line-window reader, which returns only a small preview.
pub const MAX_PREVIEW_FILE_BYTES: usize = 64 * 1024 * 1024;
```

**ОС:** Windows/Linux/macOS — `tokio::fs::write`, разделители нормализуются в `/` внутри логического пути.

#### `edit`
**Файл:** `crates/tool-runtime/src/tools/patch.rs`
**Что делает:** Применяет к одному файлу либо unified diff (`patch`), либо точную замену `old_text` → `new_text`; `expected_hash` обязателен, файл читается и пишется через ревизионную границу. Сохраняет CRLF-окончания исходника.

**Регистрация (константы и запись в registry):**

`crates/tool-runtime/src/tools/patch.rs:7-29`
```rust
/// Registry identifier for unified-diff or exact-text file patching.
pub const NAME: &str = "edit";
/// Short user-facing summary shown in tool catalogs.
pub const DESCRIPTION: &str =
    "Apply a unified diff or exact old_text/new_text replacement to one workspace file";
/// Permission required to modify workspace contents.
pub const PERMISSIONS: &[Permission] = &[Permission::FilesystemWrite];
/// Maximum duration for one patch operation.
pub const TIMEOUT: Duration = Duration::from_secs(10);
/// Maximum UTF-8 byte length accepted for a patch payload.
pub const MAX_PATCH_BYTES: usize = 131_072;

#[derive(Deserialize)]
struct Input {
    path: String,
    #[serde(default)]
    patch: Option<String>,
    #[serde(default)]
    old_text: Option<String>,
    #[serde(default)]
    new_text: Option<String>,
    expected_hash: String,
}
```

`crates/tool-runtime/src/registry.rs:446-451`
```rust
        registry.register(ToolDefinition {
            name: tools::patch::NAME,
            description: tools::patch::DESCRIPTION,
            permissions: tools::patch::PERMISSIONS,
            timeout: tools::patch::TIMEOUT,
        });
```

`crates/tool-runtime/src/registry.rs:1315`
```rust
            tools::patch::NAME => tools::patch::execute(ctx, input).await,
```

**Схема аргументов:**

`crates/tool-runtime/src/manifest.rs:187-196`
```rust
        "edit" => object(
            serde_json::json!({
                "path": string("Logical namespace/path"),
                "patch": string("Unified diff (optional if old_text and new_text are provided)"),
                "old_text": string("Exact text snippet to replace (simpler alternative to unified diff patch)"),
                "new_text": string("Replacement text for old_text"),
                "expected_hash": string("SHA-256 hash from read")
            }),
            &["path", "expected_hash"],
        ),
```

**Валидация аргументов:** `edit` валидируется дважды в registry — до политики (`registry.rs:1140-1142` и `1218-1220`) и на пути после durable-approval (`registry.rs:1515-1517`), всё через `validate_input`.

`crates/tool-runtime/src/tools/patch.rs:43-89`
```rust
fn validate_payload_bytes(payload: &str, label: &str) -> Result<(), ToolError> {
    if payload.len() > MAX_PATCH_BYTES {
        return Err(invalid_input(format!(
            "{label} exceeds 131072-byte limit; split it into smaller patches"
        )));
    }
    Ok(())
}

fn parse_mode(input: &Input) -> Result<PatchMode, ToolError> {
    if let (Some(old_text), Some(new_text)) = (&input.old_text, &input.new_text) {
        if old_text.is_empty() {
            return Err(invalid_input("old_text must not be empty"));
        }
        validate_payload_bytes(old_text, "old_text")?;
        validate_payload_bytes(new_text, "new_text")?;
        return Ok(PatchMode::ExactReplace {
            old_text: old_text.clone(),
            new_text: new_text.clone(),
        });
    }
    if input.old_text.is_some() || input.new_text.is_some() {
        return Err(invalid_input(
            "both old_text and new_text must be provided together",
        ));
    }
    if let Some(patch) = &input.patch {
        validate_payload_bytes(patch, "patch")?;
        return Ok(PatchMode::UnifiedDiff(patch.clone()));
    }
    Err(invalid_input(
        "provide either `patch` (unified diff) or both `old_text` and `new_text`",
    ))
}

fn parse_input(value: Value) -> Result<(Input, PatchMode), ToolError> {
    let input: Input =
        serde_json::from_value(value).map_err(|error| invalid_input(error.to_string()))?;
    let mode = parse_mode(&input)?;
    Ok((input, mode))
}

pub(crate) fn validate_input(value: &Value) -> Result<(), ToolError> {
    let input: Input =
        serde_json::from_value(value.clone()).map_err(|error| invalid_input(error.to_string()))?;
    parse_mode(&input).map(|_| ())
}
```

`crates/tool-runtime/src/registry.rs:1218-1220`
```rust
        if name == tools::patch::NAME {
            tools::patch::validate_input(&input)?;
        }
```

**Исполнение:**

`crates/tool-runtime/src/tools/patch.rs:370-426`
```rust
pub async fn execute(ctx: &ToolContext, value: Value) -> Result<ToolResult, ToolError> {
    let (input, mode) = parse_input(value)?;
    let (_, original) = crate::revision_safe_workspace_files::read(ctx, &input.path)
        .await
        .map_err(|error| {
            if matches!(error, crate::revision_safe_workspace_files::RevisionError::Io(ref io) if io.kind() == std::io::ErrorKind::NotFound) {
                return ToolError::NotFound {
                    tool: NAME.to_string(),
                    path: input.path.clone(),
                    hint: String::new(),
                };
            }
            if matches!(
                &error,
                crate::revision_safe_workspace_files::RevisionError::NotAFile
            ) {
                return ToolError::InvalidInput {
                    tool: NAME.to_string(),
                    message: "path is a directory, not a file".to_string(),
                };
            }
            crate::revision_safe_workspace_files::permission(
                error,
                NAME,
                Permission::FilesystemWrite,
            )
        })?;

    let line_ending = if original.contains("\r\n") {
        "\r\n"
    } else {
        "\n"
    };

    let (result, hunks_applied) = match mode {
        PatchMode::UnifiedDiff(patch) => apply_unified_diff(&original, &patch, line_ending)?,
        PatchMode::ExactReplace { old_text, new_text } => (
            apply_exact_replace(&original, &old_text, &new_text, line_ending)?,
            1,
        ),
    };

    let file_ref = crate::revision_safe_workspace_files::write(
        ctx,
        &input.path,
        result.as_bytes(),
        Some(&input.expected_hash),
    )
    .await
    .map_err(|error| {
        crate::revision_safe_workspace_files::permission(error, NAME, Permission::FilesystemWrite)
    })?;
    Ok(ToolResult {
        output: format!("applied {hunks_applied} hunk(s)"),
        structured: json!({"path": input.path, "hunks_applied": hunks_applied, "bytes": result.len(), "content_hash": file_ref.content_hash, "new_hash": file_ref.content_hash, "revision": file_ref.revision, "namespace": file_ref.namespace.as_str(), "change_set": {"status": "observed", "path": file_ref.path}}),
    })
}
```

`crates/tool-runtime/src/tools/patch.rs:297-357` (режим точной замены; unified diff применяется `apply_unified_diff`, строки 268-295)
```rust
fn apply_exact_replace(
    original: &str,
    old_text: &str,
    new_text: &str,
    line_ending: &str,
) -> Result<String, ToolError> {
    let matches: Vec<usize> = original
        .match_indices(old_text)
        .map(|(idx, _)| idx)
        .collect();
    if matches.len() == 1 {
        let idx = matches[0];
        let normalized_new = if line_ending == "\r\n" && !new_text.contains("\r\n") {
            new_text.replace('\n', "\r\n")
        } else {
            new_text.to_string()
        };
        let mut result = String::with_capacity(original.len() + normalized_new.len());
        result.push_str(&original[..idx]);
        result.push_str(&normalized_new);
        result.push_str(&original[idx + old_text.len()..]);
        return Ok(result);
    }
    if matches.len() > 1 {
        return Err(ToolError::Execution(format!(
            "patch context mismatch: old_text matched {} places; include more surrounding lines to make it unique",
            matches.len()
        )));
    }

    // Fallback: compare with normalized LF line endings so Windows CRLF files
    // still match LF snippets generated by models.
    let norm_original = original.replace("\r\n", "\n");
    let norm_old = old_text.replace("\r\n", "\n");
    let norm_matches: Vec<usize> = norm_original
        .match_indices(&norm_old)
        .map(|(idx, _)| idx)
        .collect();
    match norm_matches.len() {
        0 => Err(ToolError::Execution(
            "patch context mismatch: old_text was not found in file; verify exact text with read"
                .into(),
        )),
        1 => {
            let idx = norm_matches[0];
            let norm_new = new_text.replace("\r\n", "\n");
            let mut replaced = String::with_capacity(norm_original.len() + norm_new.len());
            replaced.push_str(&norm_original[..idx]);
            replaced.push_str(&norm_new);
            replaced.push_str(&norm_original[idx + norm_old.len()..]);
            if line_ending == "\r\n" {
                Ok(replaced.replace('\n', "\r\n"))
            } else {
                Ok(replaced)
            }
        }
        count => Err(ToolError::Execution(format!(
            "patch context mismatch: old_text matched {count} places; include more surrounding lines to make it unique"
        ))),
    }
}
```

**Ошибки и таймауты:** `TIMEOUT = 10s`, потолок payload `MAX_PATCH_BYTES = 131072` на `patch`/`old_text`/`new_text`. `ToolError::InvalidInput` — невалидные поля, неполная пара `old_text`/`new_text`, превышение лимита, каталог вместо файла; `ToolError::NotFound` — отсутствующий файл; `ToolError::Execution("patch context mismatch…")` — хунк не найден/неоднозначен/вне границ; `Stale` (из `write`) → `Execution`, `Escape` → `WorkspaceBoundaryDenied(FilesystemWrite)`. Патч не применяется частично: запись выполняется только после успешного построения результата. Таймаут — общая обёртка registry.

**Sandbox / ограничения путей / whitelist:** чтение `revision_safe_workspace_files::read` (namespace-граница, `reject_symlink`, лимит `MAX_FILE_BYTES` 4 MiB) и запись `revision_safe_workspace_files::write` с `Some(&input.expected_hash)` — то есть перезапись всегда через сверку ревизии. `ctx.sandbox()` не используется.

**ОС:** Windows/Linux/macOS; CRLF определяется по содержимому (`original.contains("\r\n")`) и восстанавливается при замене, а `strip_cr`/`split_lines_preserving_trailing` делают разбор diff устойчивым к `\r\n` и отсутствию завершающего перевода строки.

## 3. Поиск, каталог инструментов, SQLite и логи

#### `glob`
**Файл:** `crates/tool-runtime/src/tools/list.rs` (константы `NAME`, `DESCRIPTION`, `PERMISSIONS`, `TIMEOUT`); фактическая реализация — общая функция `list_entries` в том же файле.
**Что делает:** рекурсивно обходит workspace от каталога `path` (по умолчанию `.`) и сопоставляет маску с путём относительно корня workspace и относительно запрошенного каталога. `*` и `?` не пересекают `/`, `**` захватывает любое число сегментов; маска без `/` (`*.rs`) дополнительно совпадает с именем файла на любой глубине. Каталоги из `SKIP_DIR_NAMES` (`.git`, `node_modules`, `target`, `dist`, `build`, `.venv`, …) не обходятся, если маска их явно не называет; symlink-и пропускаются на обоих уровнях (`WorkspaceSandbox` и обход).

**Регистрация (константы и запись в registry):**
`crates/tool-runtime/src/registry.rs:476-487`
```rust
        registry.register(ToolDefinition {
            name: tools::list::NAME,
            description: tools::list::DESCRIPTION,
            permissions: tools::list::PERMISSIONS,
            timeout: tools::list::TIMEOUT,
        });
        registry.register(ToolDefinition {
            name: tools::list::LIST_NAME,
            description: tools::list::LIST_DESCRIPTION,
            permissions: tools::list::LIST_PERMISSIONS,
            timeout: tools::list::LIST_TIMEOUT,
        });
```

**Схема аргументов:**
`crates/tool-runtime/src/manifest.rs:286-316`
```rust
        "glob" => object(
            serde_json::json!({
                "path": string("Workspace-relative directory to search from (default `.`)"),
                "pattern": {
                    "description": "One glob mask or a list of masks (for example '**/*.rs' or ['crates/*/Cargo.toml'])",
                    "anyOf": [
                        {"type": "string"},
                        {"type": "array", "items": {"type": "string"}, "minItems": 1}
                    ]
                },
                "limit": {
                    "type": "integer",
                    "minimum": 1,
                    "maximum": 4096,
                    "description": "Maximum matches to return (default 200)"
                }
            }),
            &["pattern"],
        ),
        "list_dir" => object(
            serde_json::json!({
                "path": string("Workspace-relative directory to list (default `.`)"),
                "limit": {
                    "type": "integer",
                    "minimum": 1,
                    "maximum": 4096,
                    "description": "Maximum directory entries to return (default 4096)"
                }
            }),
            &[],
        ),
```

**Валидация аргументов:**
`crates/tool-runtime/src/tools/list.rs:47-68`
```rust
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct GlobInput {
    #[serde(default = "default_path")]
    path: String,
    /// One glob mask or a list of masks.
    #[serde(default, alias = "globs", alias = "glob", alias = "mask")]
    pattern: Option<super::StringOrVec>,
    /// Maximum number of matches to return (default 200, hard maximum 4096).
    #[serde(default, deserialize_with = "super::deserialize_optional_usize")]
    limit: Option<usize>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ListDirInput {
    #[serde(default = "default_path")]
    path: String,
    /// Maximum number of entries to return (default 4096, hard maximum 4096).
    #[serde(default, deserialize_with = "super::deserialize_optional_usize")]
    limit: Option<usize>,
}
```
`crates/tool-runtime/src/tools/list.rs:350-379`
```rust
fn normalize_patterns(patterns: &[String]) -> Result<Vec<String>, ToolError> {
    let mut normalized = Vec::new();
    for pattern in patterns {
        let pattern = pattern.trim().replace('\\', "/");
        if pattern.is_empty() {
            continue;
        }
        if pattern.starts_with('/') || pattern.split('/').any(|segment| segment == "..") {
            return Err(ToolError::InvalidInput {
                tool: NAME.to_string(),
                message: "pattern must stay inside the workspace".to_string(),
            });
        }
        if pattern.chars().count() > MAX_PATTERN_CHARS {
            return Err(ToolError::InvalidInput {
                tool: NAME.to_string(),
                message: format!("pattern exceeds {MAX_PATTERN_CHARS} characters"),
            });
        }
        let pattern = pattern.strip_prefix("./").unwrap_or(&pattern).to_string();
        normalized.push(pattern);
        if normalized.len() > MAX_PATTERNS {
            return Err(ToolError::InvalidInput {
                tool: NAME.to_string(),
                message: format!("at most {MAX_PATTERNS} patterns are accepted"),
            });
        }
    }
    Ok(normalized)
}
```
Дополнительно `execute` отклоняет пустой список масок: `glob requires at least one pattern; use list_dir to list a directory` (`list.rs:98-103`). `list_dir` не принимает `pattern`, так как `ListDirInput` помечен `deny_unknown_fields`.

**Исполнение:**
`crates/tool-runtime/src/tools/list.rs:86-105`
```rust
pub async fn execute(ctx: &ToolContext, value: serde_json::Value) -> Result<ToolResult, ToolError> {
    let input: GlobInput =
        serde_json::from_value(value).map_err(|error| ToolError::InvalidInput {
            tool: NAME.to_string(),
            message: error.to_string(),
        })?;
    let patterns = normalize_patterns(
        &input
            .pattern
            .map(super::StringOrVec::into_vec)
            .unwrap_or_default(),
    )?;
    if patterns.is_empty() {
        return Err(ToolError::InvalidInput {
            tool: NAME.to_string(),
            message: "glob requires at least one pattern; use list_dir to list a directory".into(),
        });
    }
    list_entries(ctx, NAME, input.path, Some(patterns), input.limit).await
}
```
`crates/tool-runtime/src/tools/list.rs:125-156`
```rust
async fn list_entries(
    ctx: &ToolContext,
    tool: &str,
    path: String,
    patterns: Option<Vec<String>>,
    requested_limit: Option<usize>,
) -> Result<ToolResult, ToolError> {
    let sandbox = ctx.sandbox()?;
    let base = sandbox.resolve_existing(&path)?;
    if !base.is_dir() {
        return Err(ToolError::InvalidInput {
            tool: tool.to_string(),
            message: "path must be a directory".to_string(),
        });
    }
    let relative_base = base
        .strip_prefix(sandbox.root())
        .unwrap_or(Path::new(""))
        .to_string_lossy()
        .replace('\\', "/");

    let default_limit = if patterns.is_some() { 200 } else { MAX_ENTRIES };
    let limit = requested_limit
        .filter(|limit| *limit > 0)
        .unwrap_or(default_limit)
        .min(MAX_ENTRIES);

    let mut items = match &patterns {
        Some(patterns) => find_matches(&sandbox, &base, patterns, limit).await?,
        None => list_directory(&base, &relative_base).await?,
    };
    items.sort_by(|left, right| left.relative.cmp(&right.relative));
```
**Ошибки и таймауты:** общий таймаут `TIMEOUT = 15s` (`list.rs:16`); registry оборачивает вызов в `tokio::time::timeout` и возвращает `ToolError::TimedOut(15s)` (`registry.rs:1270-1273`). `InvalidInput` — пустой набор масок, маска с ведущим `/` или сегментом `..`, маска длиннее 512 символов, больше 16 масок, `path` не каталог. `NotFound` приходит от sandbox с подсказкой и списком доступных записей; `WorkspaceBoundaryDenied` — при выходе за корень; `Execution` — `list failed: …`, `glob failed: …`, `glob walk exceeded the workspace entry budget`.
**Sandbox / ограничения путей / whitelist:** путь резолвится только через `WorkspaceSandbox::resolve_existing` (канонизация + проверка `starts_with(root)`); traversal и абсолютные маски запрещены. Лимиты: `MAX_ENTRIES = 4_096`, `MAX_WALK_ENTRIES = 200_000`, `MAX_OUTPUT_BYTES = 1 MiB`, `MAX_PATTERNS = 16`, `MAX_PATTERN_CHARS = 512` (`list.rs:26-30`); при превышении вывода добавляется `... [listing truncated]`. Symlink-и при обходе не разыменовываются.
**ОС:** Windows/Linux/macOS; разделители нормализуются в `/` при формировании относительных путей.

#### `list_dir`
**Файл:** `crates/tool-runtime/src/tools/list.rs` (константы `LIST_NAME`, `LIST_DESCRIPTION`, `LIST_PERMISSIONS`, `LIST_TIMEOUT`).
**Что делает:** перечисляет записи одного каталога (не рекурсивно), каталоги помечает суффиксом `/`, сортирует по относительному пути и отдаёт `entries`, `details` (`path`, `type`, `size`) и `truncated`.

**Регистрация (константы и запись в registry):**
`crates/tool-runtime/src/registry.rs:482-487`
```rust
        registry.register(ToolDefinition {
            name: tools::list::LIST_NAME,
            description: tools::list::LIST_DESCRIPTION,
            permissions: tools::list::LIST_PERMISSIONS,
            timeout: tools::list::LIST_TIMEOUT,
        });
```

**Схема аргументов:**
`crates/tool-runtime/src/manifest.rs:305-316`
```rust
        "list_dir" => object(
            serde_json::json!({
                "path": string("Workspace-relative directory to list (default `.`)"),
                "limit": {
                    "type": "integer",
                    "minimum": 1,
                    "maximum": 4096,
                    "description": "Maximum directory entries to return (default 4096)"
                }
            }),
            &[],
        ),
```

**Валидация аргументов:**
`crates/tool-runtime/src/tools/list.rs:60-68`
```rust
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ListDirInput {
    #[serde(default = "default_path")]
    path: String,
    /// Maximum number of entries to return (default 4096, hard maximum 4096).
    #[serde(default, deserialize_with = "super::deserialize_optional_usize")]
    limit: Option<usize>,
}
```
`limit` принимает число или строку (`super::deserialize_optional_usize`, `mod.rs:81-104`), значение `0` трактуется как «по умолчанию». Лишние поля (например `pattern`) отклоняются благодаря `deny_unknown_fields`.

**Исполнение:**
`crates/tool-runtime/src/tools/list.rs:113-123`
```rust
pub async fn list_dir(
    ctx: &ToolContext,
    value: serde_json::Value,
) -> Result<ToolResult, ToolError> {
    let input: ListDirInput =
        serde_json::from_value(value).map_err(|error| ToolError::InvalidInput {
            tool: LIST_NAME.to_string(),
            message: error.to_string(),
        })?;
    list_entries(ctx, LIST_NAME, input.path, None, input.limit).await
}
```
Дальше работает общий `list_entries` (см. `glob`): резолв пути, `list_directory`, ограничение `MAX_ENTRIES`, обрезка по `MAX_OUTPUT_BYTES`.
**Ошибки и таймауты:** `LIST_TIMEOUT = 15s` (`list.rs:25`) → `ToolError::TimedOut(15s)`; `InvalidInput` для не-каталога и лишних полей; `NotFound`/`WorkspaceBoundaryDenied` от sandbox; `Execution` при ошибках чтения каталога.
**Sandbox / ограничения путей / whitelist:** только `WorkspaceSandbox::resolve_existing`; максимум 4096 записей и 1 MiB текстового вывода, symlink-и не разыменовываются при отдаче типа (используется `entry.file_type()`).
**ОС:** Windows/Linux/macOS.

#### `grep`
**Файл:** `crates/tool-runtime/src/tools/search.rs` (константы `NAME`, `DESCRIPTION`, `PERMISSIONS`, `TIMEOUT`).
**Что делает:** ищет текст в файлах workspace. Сначала запускает `rg --json` (literal по умолчанию, `--fixed-strings`); если бинарник не найден — переходит на встроенный обход в `spawn_blocking`, поддерживающий literal и regex-режим. Результат: `matches` с `path` (относительно workspace), `line`, `text`, плюс `count` и `engine` (`ripgrep`/`fallback`).

**Регистрация (константы и запись в registry):**
`crates/tool-runtime/src/registry.rs:452-457`
```rust
        registry.register(ToolDefinition {
            name: tools::search::NAME,
            description: tools::search::DESCRIPTION,
            permissions: tools::search::PERMISSIONS,
            timeout: tools::search::TIMEOUT,
        });
```

**Схема аргументов:**
`crates/tool-runtime/src/manifest.rs:252-285`
```rust
        "grep" => object(
            serde_json::json!({
                "query": {
                    "description": "Literal substring or list of literal substrings to match (any matches). Searches are literal by default, so regex syntax such as |, parentheses, or . is matched as ordinary text. Set regex=true to interpret query as a regular expression.",
                    "anyOf": [
                        {"type": "string"},
                        {"type": "array", "items": {"type": "string"}, "minItems": 1}
                    ]
                },
                "path": string("Optional workspace path"),
                "glob": {
                    "description": "Optional glob or list of globs to filter files (e.g. '*.rs' or ['*.rs', '*.toml'])",
                    "anyOf": [
                        {"type": "string"},
                        {"type": "array", "items": {"type": "string"}}
                    ]
                },
                "limit": {
                    "type": "integer",
                    "minimum": 1,
                    "maximum": 1000,
                    "description": "Maximum matches to return (default 100, max 1000)"
                },
                "regex": {
                    "type": "boolean",
                    "description": "Set true whenever query contains regular-expression syntax or alternation such as |. Without this flag the query is a literal substring. Supported with ripgrep or the built-in fallback; default false."
                },
                "ignore_case": {
                    "type": "boolean",
                    "description": "Case-insensitive match; default false"
                }
            }),
            &["query"],
        ),
```

**Валидация аргументов:**
`crates/tool-runtime/src/tools/search.rs:51-66`
```rust
#[derive(Deserialize)]
struct Input {
    #[serde(alias = "pattern", alias = "text")]
    query: super::StringOrVec,
    path: Option<String>,
    glob: Option<super::StringOrVec>,
    #[serde(default, deserialize_with = "super::deserialize_optional_usize")]
    limit: Option<usize>,
    /// Treat `query` as a regular expression. Defaults to a literal
    /// substring match, which behaves identically with and without ripgrep.
    #[serde(default, deserialize_with = "super::deserialize_flexible_bool")]
    regex: bool,
    /// Match case-insensitively.
    #[serde(default, deserialize_with = "super::deserialize_flexible_bool")]
    ignore_case: bool,
}
```
Семантическая проверка (`search.rs:83-113`): пустой `query` (в том числе пустой массив) → `query must not be empty`; `glob`, начинающийся с `-`, → `invalid glob`; `limit` по умолчанию 100 и обрезается до 1000. `regex`/`ignore_case` принимают `"true"/"1"/"yes"` и `"false"/"0"/"no"` через `deserialize_flexible_bool` (`mod.rs:113-132`). Принудительный fallback задаётся переменной окружения `EVOHIME_SEARCH_FORCE_FALLBACK`; он поддерживает регулярные выражения встроенным механизмом.

**Исполнение:**
`crates/tool-runtime/src/tools/search.rs:95-162`
```rust
    let sandbox = ctx.sandbox()?;
    let base = match input.path.as_deref() {
        Some(path) => sandbox.resolve_existing(path)?,
        None => sandbox.root().to_path_buf(),
    };
    let globs: Vec<String> = input
        .glob
        .map(super::StringOrVec::into_vec)
        .unwrap_or_default()
        .into_iter()
        .filter(|glob| !glob.trim().is_empty())
        .collect();
    if globs.iter().any(|glob| glob.starts_with('-')) {
        return Err(ToolError::InvalidInput {
            tool: NAME.into(),
            message: "invalid glob".into(),
        });
    }
    let limit = input.limit.unwrap_or(100).min(1000);
    let force_fallback = std::env::var("EVOHIME_SEARCH_FORCE_FALLBACK")
        .ok()
        .map(|value| {
            matches!(
                value.trim().to_ascii_lowercase().as_str(),
                "1" | "true" | "yes" | "on"
            )
        })
        .unwrap_or(false);

    if !force_fallback {
        match ripgrep_search(
            sandbox.root(),
            &base,
            &queries,
            &globs,
            limit,
            input.regex,
            input.ignore_case,
        )
        .await
        {
            Ok(matches) => {
                return Ok(search_result(matches, "ripgrep"));
            }
            Err(RgFailure::Missing) => {
                // fall through to walk fallback
            }
            Err(RgFailure::Failed(message)) => {
                return Err(ToolError::Execution(message));
            }
        }
    }
    let regexes = if input.regex {
        Some(
            compile_regexes(&queries, input.ignore_case).map_err(|error| {
                ToolError::InvalidInput {
                    tool: NAME.into(),
                    message: format!("invalid regular expression: {error}"),
                }
            })?,
        )
    } else {
        None
    };
    let root = sandbox.root().to_path_buf();
    let ignore_case = input.ignore_case;
    let matches = tokio::task::spawn_blocking(move || {
        fallback_search(
            &root,
            &base,
            &queries,
            &globs,
            limit,
            ignore_case,
            regexes.as_deref(),
        )
    })
    .await
    .map_err(|error| ToolError::Execution(format!("search worker failed: {error}")))?;

    Ok(search_result(matches, "fallback"))
```
`crates/tool-runtime/src/tools/search.rs:182-225` — параметры запуска ripgrep:
```rust
    let mut command = Command::new("rg");
    command.args([
        "--json",
        "--no-heading",
        "--color",
        "never",
        "--no-follow",
        "--max-filesize",
        "4M",
    ]);
    if !regex {
        command.arg("--fixed-strings");
    }
    if ignore_case {
        command.arg("--ignore-case");
    }
    // `-e` keeps queries that start with `-` from being parsed as flags.
    for query in queries {
        command.args(["-e", query.as_str()]);
    }
    command
        .arg(base)
        .current_dir(workspace_root)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    for glob in globs {
        command.args(["--glob", glob.as_str()]);
    }
    for pattern in [
        "!.env*",
        "!*.pem",
        "!*.key",
        "!**/id_rsa",
        "!**/id_ed25519",
        "!**/secrets.yml",
        "!**/secrets.yaml",
    ] {
        command.args(["--glob", pattern]);
    }
    for dir in HARD_SKIP_DIR_NAMES {
        let pattern = format!("!**/{dir}/**");
        command.args(["--glob", pattern.as_str()]);
    }
```
**Ошибки и таймауты:** `TIMEOUT = 15s` (`search.rs:18`) → `ToolError::TimedOut(15s)`; `InvalidInput` для пустого запроса, «плохого» glob и некорректного регулярного выражения; `Execution` при ошибке запуска/чтения ripgrep и падении worker-потока. Внутри ripgrep-ветки stdout ограничен 4 MiB, stderr — 64 KiB, при достижении лимита совпадений или переполнении процесс убивается (`kill_on_drop(true)`).
**Sandbox / ограничения путей / whitelist:** база поиска резолвится через `WorkspaceSandbox` (без этого — корень workspace). Жёсткие исключения (`search.rs:20-49`, `492-517`): каталоги `.git`, `.svn`, `.aws`, `.azure`, `.docker`, `.gnupg`, `.kube`; файлы `.env*`, `*.pem`, `*.key`, `id_rsa`, `id_ed25519`, `secrets.yml/.yaml`, `.netrc`, `.npmrc`, `credentials(.json)`, `token(.json)`, `auth.json`; компоненты с alternate data stream (`file:stream`) отбрасываются. Fallback дополнительно пропускает генерируемые каталоги (`SKIP_DIR_NAMES`), файлы > 4 MiB, двоичные файлы (наличие `\0`), обрезает строку до 16 KiB символов.
**ОС:** Windows/Linux/macOS (ripgrep — внешний бинарник, при отсутствии работает fallback; ADS-проверка актуальна для NTFS).

#### `tool_search`
**Файл:** `crates/tool-runtime/src/tools/meta.rs` (константы `SEARCH_NAME`, `SEARCH_DESCRIPTION`); исполнение — в Core, `crates/evohime-core/src/core_agent_execution.rs`.
**Что делает:** лексический поиск по авторизованному снимку каталога инструментов (`adaptive_tool_catalog::select_deterministic`, максимум `DEFAULT_MAX_TOOLS = 8`), возвращает `id`, `description`, `category`. Найденные id добавляются в `discovered_tool_ids`, чтобы попасть в разрешённый набор вызовов.

**Регистрация (константы и запись в registry):**
`crates/tool-runtime/src/registry.rs:458-475`
```rust
        for (name, description) in [
            (tools::meta::SEARCH_NAME, tools::meta::SEARCH_DESCRIPTION),
            (
                tools::meta::DESCRIBE_NAME,
                tools::meta::DESCRIBE_DESCRIPTION,
            ),
            (
                tools::meta::SKILL_LOAD_NAME,
                tools::meta::SKILL_LOAD_DESCRIPTION,
            ),
        ] {
            registry.register(ToolDefinition {
                name,
                description,
                permissions: tools::meta::PERMISSIONS,
                timeout: tools::meta::TIMEOUT,
            });
        }
```
Права пустые: `PERMISSIONS: &[]` (`meta.rs:22`), `TIMEOUT = 2s` (`meta.rs:24`).

**Схема аргументов:**
`crates/tool-runtime/src/manifest.rs:108-111`
```rust
        "tool_search" => object(
            serde_json::json!({"query":string("Lexical search query")}),
            &["query"],
        ),
```

**Валидация аргументов:**
`crates/tool-runtime/src/tools/meta.rs:26-30`
```rust
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct SearchInput {
    query: String,
}
```
`crates/tool-runtime/src/tools/meta.rs:57-70`
```rust
pub fn parse_search(value: Value) -> Result<String, ToolError> {
    let input: SearchInput =
        serde_json::from_value(value).map_err(|error| ToolError::InvalidInput {
            tool: SEARCH_NAME.into(),
            message: error.to_string(),
        })?;
    if input.query.trim().is_empty() || input.query.len() > 512 {
        return Err(ToolError::InvalidInput {
            tool: SEARCH_NAME.into(),
            message: "query must contain 1..512 characters".into(),
        });
    }
    Ok(input.query)
}
```

**Исполнение:**
`crates/tool-runtime/src/tools/meta.rs:44-53` — прямой вызов через registry закрыт:
```rust
/// This adapter is intercepted by Core, where the authorized catalog snapshot
/// is available. Direct registry execution fails closed rather than exposing a
/// process-global catalog.
#[allow(dead_code)]
pub async fn execute(_ctx: &ToolContext, input: Value) -> Result<ToolResult, ToolError> {
    let _ = input;
    Err(ToolError::Execution(
        "tool meta-tools require the Core catalog runtime".into(),
    ))
}
```
`crates/evohime-core/src/core_agent_execution.rs:4534-4566`
```rust
                    match if call.name == "tool_search" {
                        let result = async {
                            let query = evohime_tool_runtime::parse_tool_search(input.clone())?;
                            let search = adaptive_tool_catalog::select_deterministic(
                                &projection,
                                &query,
                                adaptive_tool_catalog::DEFAULT_MAX_TOOLS,
                            )
                            .map_err(|error| {
                                evohime_tool_runtime::ToolError::Execution(error.to_string())
                            })?;
                            discovered_tool_ids.extend(search.selected_ids.iter().cloned());
                            let results = search
                                .selected_ids
                                .iter()
                                .filter_map(|id| {
                                    projection.tools.iter().find(|tool| &tool.tool_id == id)
                                })
                                .map(|tool| {
                                    serde_json::json!({
                                        "id": tool.tool_id,
                                        "description": tool.description,
                                        "category": evohime_tool_runtime::tool_namespace(&tool.tool_id)
                                    })
                                })
                                .collect::<Vec<_>>();
                            Ok(evohime_tool_runtime::ToolResult {
                                output: serde_json::to_string(&results).unwrap_or_default(),
                                structured: serde_json::json!({"query": query, "results": results}),
                            })
                        }
                        .await;
                        result
```
**Ошибки и таймауты:** `TIMEOUT = 2s` → `ToolError::TimedOut(2s)`; `InvalidInput` для пустого/длиннее 512 символов запроса и лишних полей; `Execution` при прямом вызове через registry и при ошибке подбора в каталоге.
**Sandbox / ограничения путей / whitelist:** нет доступа к файловой системе, сети и shell (`PERMISSIONS` пустой); поиск идёт только по `projection.tools` — авторизованному снимку каталога, не по глобальному состоянию процесса.
**ОС:** Windows/Linux/macOS.

#### `tool_describe`
**Файл:** `crates/tool-runtime/src/tools/meta.rs` (константы `DESCRIBE_NAME`, `DESCRIBE_DESCRIPTION`); исполнение — в Core.
**Что делает:** по `id` возвращает полное описание инструмента из авторизованного манифеста: `id`, `description`, `category`, `schema`, `required_permissions`, `side_effect`, `approval`; для неизвестного id — `found: false` через `meta_tool_not_found`.

**Регистрация (константы и запись в registry):**
`crates/tool-runtime/src/registry.rs:458-475`
```rust
        for (name, description) in [
            (tools::meta::SEARCH_NAME, tools::meta::SEARCH_DESCRIPTION),
            (
                tools::meta::DESCRIBE_NAME,
                tools::meta::DESCRIBE_DESCRIPTION,
            ),
            (
                tools::meta::SKILL_LOAD_NAME,
                tools::meta::SKILL_LOAD_DESCRIPTION,
            ),
        ] {
            registry.register(ToolDefinition {
                name,
                description,
                permissions: tools::meta::PERMISSIONS,
                timeout: tools::meta::TIMEOUT,
            });
        }
```

**Схема аргументов:**
`crates/tool-runtime/src/manifest.rs:112-115`
```rust
        "tool_describe" => object(
            serde_json::json!({"id":string("Authorized tool identifier")}),
            &["id"],
        ),
```

**Валидация аргументов:**
`crates/tool-runtime/src/tools/meta.rs:32-36`
```rust
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct DescribeInput {
    id: String,
}
```
`crates/tool-runtime/src/tools/meta.rs:74-87`
```rust
pub fn parse_describe(value: Value) -> Result<String, ToolError> {
    let input: DescribeInput =
        serde_json::from_value(value).map_err(|error| ToolError::InvalidInput {
            tool: DESCRIBE_NAME.into(),
            message: error.to_string(),
        })?;
    if input.id.trim().is_empty() || input.id.len() > 128 {
        return Err(ToolError::InvalidInput {
            tool: DESCRIBE_NAME.into(),
            message: "id must contain 1..128 characters".into(),
        });
    }
    Ok(input.id)
}
```

**Исполнение:**
`crates/evohime-core/src/core_agent_execution.rs:4567-4591`
```rust
                    } else if call.name == "tool_describe" {
                        let result = async {
                            let id = evohime_tool_runtime::parse_tool_describe(input.clone())?;
                            let Some(manifest) = authorized_manifests
                                .iter()
                                .find(|manifest| manifest.tool_id == id)
                            else {
                                return Ok(evohime_tool_runtime::meta_tool_not_found(&id));
                            };
                            let structured = serde_json::json!({
                                "id": manifest.tool_id,
                                "description": manifest.description,
                                "category": evohime_tool_runtime::tool_namespace(&manifest.tool_id),
                                "schema": manifest.input_schema,
                                "required_permissions": manifest.required_permissions,
                                "side_effect": manifest.side_effect,
                                "approval": manifest.approval
                            });
                            Ok(evohime_tool_runtime::ToolResult {
                                output: structured.to_string(),
                                structured,
                            })
                        }
                        .await;
                        result
```
**Ошибки и таймауты:** `TIMEOUT = 2s` → `ToolError::TimedOut(2s)`; `InvalidInput` для пустого/длиннее 128 символов id и лишних полей. Неизвестный id — не ошибка, а `ToolResult` с `{"id": ..., "found": false}` (`meta.rs:107-113`).
**Sandbox / ограничения путей / whitelist:** файловая система, сеть и shell недоступны; отдаются только поля манифеста из `authorized_manifests`, то есть список разрешённых инструментов, а не весь registry.
**ОС:** Windows/Linux/macOS.

#### `skill_load`
**Файл:** `crates/tool-runtime/src/tools/meta.rs` (константы `SKILL_LOAD_NAME`, `SKILL_LOAD_DESCRIPTION`); исполнение — в Core через `SkillRegistry`.
**Что делает:** явно загружает тело одного доверенного workspace-skill после discovery метаданных, отдаёт текст и метаданные (`skill_id`, `version`, `content_hash`, `cache_hit`, `allowed_tools`, `truncated`), пишет трассу `skill.loaded` и событие в journal.

**Регистрация (константы и запись в registry):**
`crates/tool-runtime/src/registry.rs:458-475`
```rust
        for (name, description) in [
            (tools::meta::SEARCH_NAME, tools::meta::SEARCH_DESCRIPTION),
            (
                tools::meta::DESCRIBE_NAME,
                tools::meta::DESCRIBE_DESCRIPTION,
            ),
            (
                tools::meta::SKILL_LOAD_NAME,
                tools::meta::SKILL_LOAD_DESCRIPTION,
            ),
        ] {
            registry.register(ToolDefinition {
                name,
                description,
                permissions: tools::meta::PERMISSIONS,
                timeout: tools::meta::TIMEOUT,
            });
        }
```

**Схема аргументов:**
`crates/tool-runtime/src/manifest.rs:116-119`
```rust
        "skill_load" => object(
            serde_json::json!({"skill_id":string("Trusted workspace skill identifier from metadata discovery")}),
            &["skill_id"],
        ),
```

**Валидация аргументов:**
`crates/tool-runtime/src/tools/meta.rs:38-42`
```rust
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct SkillLoadInput {
    skill_id: String,
}
```
`crates/tool-runtime/src/tools/meta.rs:91-105`
```rust
pub fn parse_skill_load(value: Value) -> Result<String, ToolError> {
    let input: SkillLoadInput =
        serde_json::from_value(value).map_err(|error| ToolError::InvalidInput {
            tool: SKILL_LOAD_NAME.into(),
            message: error.to_string(),
        })?;
    let trimmed = input.skill_id.trim();
    if trimmed.is_empty() || trimmed.len() > 128 {
        return Err(ToolError::InvalidInput {
            tool: SKILL_LOAD_NAME.into(),
            message: "skill_id must contain 1..128 characters".into(),
        });
    }
    Ok(trimmed.to_owned())
}
```

**Исполнение:**
`crates/evohime-core/src/core_agent_execution.rs:4592-4656`
```rust
                    } else if call.name == evohime_tool_runtime::SKILL_LOAD_NAME {
                        let result = async {
                            let skill_id = evohime_tool_runtime::parse_skill_load(input.clone())?;
                            match skill_registry.load_for_agent(
                                &skill_id,
                                &parent_skill_tools,
                                &parent_skill_capabilities,
                            ) {
                                Ok(loaded) => {
                                    let trace_payload = serde_json::json!({
                                        "task_id": task_id,
                                        "skill_id": loaded.skill_id,
                                        "version": loaded.version,
                                        "content_hash": loaded.content_hash,
                                        "cache_hit": loaded.cache_hit,
                                        "truncated": loaded.truncated
                                    });
                                    write_model_trace("skill.loaded", trace_payload.clone());
                                    if let Some(journal) = &self.journal {
                                        let database = journal.database();
                                        let database = database.lock().await;
                                        if let Err(error) = database.append_event(
                                            &format!("skill:{}", loaded.skill_id),
                                            "skill.loaded",
                                            &serde_json::to_vec(&trace_payload).unwrap_or_default(),
                                        ) {
                                            tracing::warn!(
                                                target = "skill.registry",
                                                %error,
                                                "agent skill trace could not be persisted"
                                            );
                                        }
                                    }
                                    let structured = serde_json::json!({
                                        "skill_id": loaded.skill_id,
                                        "version": loaded.version,
                                        "content_hash": loaded.content_hash,
                                        "cache_hit": loaded.cache_hit,
                                        "allowed_tools": loaded.allowed_tools,
                                        "truncated": loaded.truncated
                                    });
                                    Ok(evohime_tool_runtime::ToolResult {
                                        output: loaded.content,
                                        structured,
                                    })
                                }
                                Err(error) => {
                                    write_model_trace(
                                        "skill.load_rejected",
                                        serde_json::json!({
                                            "task_id": task_id,
                                            "skill_id": skill_id,
                                            "error_code": error.code()
                                        }),
                                    );
                                    Err(evohime_tool_runtime::ToolError::Execution(format!(
                                        "skill_load rejected ({}): {}",
                                        error.code(),
                                        error
                                    )))
                                }
                            }
                        }
                        .await;
                        result
```
**Ошибки и таймауты:** `TIMEOUT = 2s` → `ToolError::TimedOut(2s)`; `InvalidInput` для пустого/длиннее 128 символов `skill_id`; `Execution` с кодом причины (`skill_load rejected (<code>): …`) при нарушении доверия, грантов или отсутствии skill.
**Sandbox / ограничения путей / whitelist:** загрузка идёт из доверенных корней `SkillRegistry` (сканируются только не-symlink каталоги, `skill_registry.rs:708-739`), тело обрезается до `MAX_SKILL_BODY_PROMPT_BYTES = 32 KiB` (`skill_registry.rs:649-669`), пакет ограничен `MAX_SKILL_BYTES = 256 KiB`, число skill — `MAX_SKILLS = 128`; инструменты выдаются как пересечение грантов родителя (`effective_permissions`), поэтому skill не может расширить права.
**ОС:** Windows/Linux/macOS.

#### `sqlite_inspect`
**Файл:** `crates/tool-runtime/src/tools/sqlite_inspect.rs` — константы, схема и валидация; исполнение вынесено в Core: `crates/evohime-core/src/sqlite_inspection_tool.rs` → `crates/evohime-local-storage/src/sqlite_inspection.rs`.
**Что делает:** открывает SQLite-файл workspace только на чтение и перечисляет пользовательские таблицы и представления (`type IN ('table','view')`, `name NOT LIKE 'sqlite_%'`) с их DDL; результат — `{"action":"tables","entries":[…],"truncated":…}`. Registry сам не исполняет инструмент: `dispatch_builtin` возвращает `SQLite inspection tools are dispatched by the Core read-only database boundary` (`registry.rs:1308-1313`).

**Регистрация (константы и запись в registry):**
`crates/tool-runtime/src/registry.rs:419-439`
```rust
        for (name, description) in [
            (
                tools::sqlite_inspect::NAME,
                tools::sqlite_inspect::DESCRIPTION,
            ),
            (
                tools::sqlite_inspect::SCHEMA_NAME,
                tools::sqlite_inspect::SCHEMA_DESCRIPTION,
            ),
            (
                tools::sqlite_inspect::QUERY_NAME,
                tools::sqlite_inspect::QUERY_DESCRIPTION,
            ),
        ] {
            registry.register(ToolDefinition {
                name,
                description,
                permissions: tools::sqlite_inspect::PERMISSIONS,
                timeout: tools::sqlite_inspect::TIMEOUT,
            });
        }
```

**Схема аргументов:**
`crates/tool-runtime/src/tools/sqlite_inspect.rs:115-149`
```rust
pub fn input_schema(action: Action) -> Value {
    let mut properties = serde_json::Map::new();
    properties.insert(
        "path".into(),
        json!({"type":"string", "minLength":1, "maxLength":4096, "description":"Workspace-relative SQLite database path"}),
    );
    let mut required = vec!["path"];
    match action {
        Action::Tables => {}
        Action::Schema => {
            properties.insert(
                "table".into(),
                json!({"type":"string", "minLength":1, "maxLength":256, "description":"Table or view name"}),
            );
            required.push("table");
        }
        Action::Query => {
            properties.insert(
                "query".into(),
                json!({"type":"string", "minLength":1, "maxLength":32768, "description":"One read-only SELECT query; query_only and SQLite authorizer enforce read-only access"}),
            );
            properties.insert(
                "limit".into(),
                json!({"type":"integer", "minimum":1, "maximum":100, "default":50}),
            );
            required.push("query");
        }
    }
    json!({
        "type": "object",
        "properties": properties,
        "required": required,
        "additionalProperties": false
    })
}
```
Манифест делегирует схему модулю: `"sqlite_inspect" => crate::tools::sqlite_inspect::input_schema(Action::Tables)` (`manifest.rs:79-87`).

**Валидация аргументов:**
`crates/tool-runtime/src/tools/sqlite_inspect.rs:57-112`
```rust
pub fn parse_input(value: Value, action: Action) -> Result<Input, ToolError> {
    let tool_name = match action {
        Action::Tables => NAME,
        Action::Schema => SCHEMA_NAME,
        Action::Query => QUERY_NAME,
    };
    let mut input: Input =
        serde_json::from_value(value).map_err(|error| ToolError::InvalidInput {
            tool: tool_name.into(),
            message: error.to_string(),
        })?;
    if input.path.trim().is_empty() || input.path.len() > 4096 {
        return Err(invalid(tool_name, "path must contain 1 to 4096 bytes"));
    }
    match action {
        Action::Tables
            if input.table.is_some() || input.query.is_some() || input.limit.is_some() =>
        {
            return Err(invalid(tool_name, "tables accepts only a database path"));
        }
        Action::Schema => {
            if input
                .table
                .as_deref()
                .is_none_or(|table| table.trim().is_empty())
            {
                return Err(invalid(tool_name, "schema requires a non-empty table name"));
            }
            if input.query.is_some() || input.limit.is_some() {
                return Err(invalid(tool_name, "schema accepts only path and table"));
            }
        }
        Action::Query => {
            let query = input.query.as_deref().unwrap_or_default().trim();
            if query.is_empty() {
                return Err(invalid(
                    tool_name,
                    "query requires a non-empty SELECT statement",
                ));
            }
            if input.table.is_some() {
                return Err(invalid(tool_name, "query does not accept table"));
            }
            if query.len() > 32 * 1024 {
                return Err(invalid(tool_name, "query exceeds the 32 KiB limit"));
            }
        }
        _ => {}
    }
    let limit = input.limit.unwrap_or(DEFAULT_ROW_LIMIT);
    if !(1..=MAX_ROW_LIMIT).contains(&limit) {
        return Err(invalid(tool_name, "limit must be between 1 and 100"));
    }
    input.limit = Some(limit);
    Ok(input)
}
```
`Input` объявлен с `#[serde(deny_unknown_fields)]` (`sqlite_inspect.rs:43-54`). Константы: `DEFAULT_ROW_LIMIT = 50`, `MAX_ROW_LIMIT = 100`.

**Исполнение:**
`crates/evohime-core/src/sqlite_inspection_tool.rs:18-59`
```rust
    let action = match name {
        evohime_tool_runtime::sqlite_inspect::NAME => {
            evohime_tool_runtime::sqlite_inspect::Action::Tables
        }
        evohime_tool_runtime::sqlite_inspect::SCHEMA_NAME => {
            evohime_tool_runtime::sqlite_inspect::Action::Schema
        }
        evohime_tool_runtime::sqlite_inspect::QUERY_NAME => {
            evohime_tool_runtime::sqlite_inspect::Action::Query
        }
        _ => {
            return Err(ToolError::Execution(
                "unknown SQLite inspection tool".into(),
            ))
        }
    };
    let input = evohime_tool_runtime::sqlite_inspect::parse_input(value, action)?;
    let path = context
        .sandbox()?
        .resolve_existing_for_tool(&input.path, name)?;
    let cancelled = Arc::new(AtomicBool::new(false));
    let worker_cancelled = Arc::clone(&cancelled);
    let action = match action {
        evohime_tool_runtime::sqlite_inspect::Action::Tables => "tables",
        evohime_tool_runtime::sqlite_inspect::Action::Schema => "schema",
        evohime_tool_runtime::sqlite_inspect::Action::Query => "query",
    };
    let table = input.table;
    let query = input.query;
    let row_limit = input
        .limit
        .unwrap_or(evohime_tool_runtime::sqlite_inspect::DEFAULT_ROW_LIMIT);
    let worker = tokio::task::spawn_blocking(move || {
        evohime_local_storage::sqlite_inspection::inspect_read_only(
            &path,
            action,
            table.as_deref(),
            query.as_deref(),
            row_limit,
            worker_cancelled,
        )
    });
```
`crates/evohime-local-storage/src/sqlite_inspection.rs:74-121` — read-only соединение и авторизатор:
```rust
    let connection = Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )?;
    connection.busy_timeout(Duration::from_millis(500))?;
    connection.pragma_update(None, "query_only", true)?;
    connection.pragma_update(None, "trusted_schema", false)?;
    connection.set_limit(Limit::SQLITE_LIMIT_LENGTH, MAX_VALUE_BYTES)?;
    connection.set_limit(
        Limit::SQLITE_LIMIT_SQL_LENGTH,
        (MAX_QUERY_BYTES + 512) as i32,
    )?;
    connection.set_limit(Limit::SQLITE_LIMIT_COLUMN, MAX_COLUMNS as i32)?;
    connection.set_limit(Limit::SQLITE_LIMIT_EXPR_DEPTH, 100)?;
    connection.set_limit(Limit::SQLITE_LIMIT_COMPOUND_SELECT, 32)?;

    let deadline = Instant::now() + QUERY_TIMEOUT;
    let timed_out = Arc::new(AtomicBool::new(false));
    let timed_out_callback = Arc::clone(&timed_out);
    let cancelled_callback = Arc::clone(&cancelled);
    let mut connection = connection;
    connection.progress_handler(
        2_000,
        Some(move || {
            if cancelled_callback.load(Ordering::Relaxed) {
                return true;
            }
            if Instant::now() >= deadline {
                timed_out_callback.store(true, Ordering::Relaxed);
                return true;
            }
            false
        }),
    )?;
    connection.authorizer(Some(|context: AuthContext<'_>| match context.action {
        AuthAction::Select | AuthAction::Read { .. } | AuthAction::Recursive => {
            Authorization::Allow
        }
        AuthAction::Function { function_name }
            if !matches!(
                function_name.to_ascii_lowercase().as_str(),
                "load_extension" | "readfile" | "writefile" | "fts3_tokenizer"
            ) =>
        {
            Authorization::Allow
        }
        _ => Authorization::Deny,
    }))?;
```
**Ошибки и таймауты:** внешний `TIMEOUT = 12s` (`sqlite_inspect.rs:24`) → `ToolError::TimedOut(12s)`; внутри `QUERY_TIMEOUT = 8s` и `SqliteInspectionError::TimedOut` (`SQLite query exceeded the 8 second time limit`), отмена задачи → `SQLite inspection cancelled`, сбой worker-потока → `SQLite inspection worker failed: …`. Ошибки `rusqlite` → `SQLite inspection failed: …`; невалидные запросы → `invalid SQLite inspection request: …`; `NotFound`/`WorkspaceBoundaryDenied` от sandbox.
**Sandbox / ограничения путей / whitelist:** путь резолвится `resolve_existing_for_tool` (только внутри workspace, канонизация). База открывается строго `SQLITE_OPEN_READ_ONLY` (запись невозможна на уровне файла), `query_only = true`, `trusted_schema = false`; авторизатор пропускает только `Select`/`Read`/`Recursive` и обычные функции, запрещая `load_extension`, `readfile`, `writefile`, `fts3_tokenizer`; лимиты: SQL ≤ 32 KiB, строк ≤ 100, колонок ≤ 32, `SQLITE_LIMIT_LENGTH = 256 KiB`, `SQLITE_LIMIT_EXPR_DEPTH = 100`, `SQLITE_LIMIT_COMPOUND_SELECT = 32`, результат ≤ 256 KiB, ячейка обрезается до 8 KiB, таблиц/представлений ≤ 100 с флагом `truncated`.
**ОС:** Windows/Linux/macOS (rusqlite/bundled SQLite, пути — нативные для ОС).

#### `sqlite_schema`
**Файл:** `crates/tool-runtime/src/tools/sqlite_inspect.rs` (константы `SCHEMA_NAME`, `SCHEMA_DESCRIPTION`) + Core/Local Storage, как у `sqlite_inspect`.
**Что делает:** возвращает сохранённый DDL одной таблицы или представления: `{"action":"schema","schema":{"type":…,"name":…,"sql":…}}`. Если объект не найден — `table or view was not found`.

**Регистрация (константы и запись в registry):**
`crates/tool-runtime/src/registry.rs:424-427`
```rust
            (
                tools::sqlite_inspect::SCHEMA_NAME,
                tools::sqlite_inspect::SCHEMA_DESCRIPTION,
            ),
```
(регистрируется тем же циклом `registry.rs:419-439`, что и `sqlite_inspect`.)

**Схема аргументов:**
`crates/tool-runtime/src/tools/sqlite_inspect.rs:124-130`
```rust
        Action::Schema => {
            properties.insert(
                "table".into(),
                json!({"type":"string", "minLength":1, "maxLength":256, "description":"Table or view name"}),
            );
            required.push("table");
        }
```
В манифесте: `"sqlite_schema" => crate::tools::sqlite_inspect::input_schema(Action::Schema)` (`manifest.rs:82-84`).

**Валидация аргументов:**
`crates/tool-runtime/src/tools/sqlite_inspect.rs:77-88`
```rust
        Action::Schema => {
            if input
                .table
                .as_deref()
                .is_none_or(|table| table.trim().is_empty())
            {
                return Err(invalid(tool_name, "schema requires a non-empty table name"));
            }
            if input.query.is_some() || input.limit.is_some() {
                return Err(invalid(tool_name, "schema accepts only path and table"));
            }
        }
```
Плюс общая проверка `path` (1..4096 байт). Дополнительно имя таблицы ограничено 256 байтами в исполнителе (`sqlite_inspection.rs:182-187`).

**Исполнение:**
`crates/evohime-local-storage/src/sqlite_inspection.rs:188-206`
```rust
    let mut statement = connection.prepare(
        "SELECT type, name, sql FROM sqlite_schema \
         WHERE name = ?1 AND type IN ('table', 'view') LIMIT 1",
    )?;
    let schema = statement
        .query_row(params![table], |row| {
            Ok(json!({
                "type": row.get::<_, String>(0)?,
                "name": row.get::<_, String>(1)?,
                "sql": row.get::<_, Option<String>>(2)?.map(|sql| bounded_text(sql.as_bytes()))
            }))
        })
        .optional()?;
    match schema {
        Some(schema) => Ok(json!({"action":"schema", "schema":schema})),
        None => Err(SqliteInspectionError::InvalidRequest(
            "table or view was not found".into(),
        )),
    }
```
**Ошибки и таймауты:** те же, что у `sqlite_inspect` (`TIMEOUT = 12s`, внутренний дедлайн 8s, отмена, ошибки rusqlite).
**Sandbox / ограничения путей / whitelist:** тот же read-only boundary; имя таблицы передаётся параметром (`params![table]`), DDL обрезается до 8 KiB через `bounded_text`.
**ОС:** Windows/Linux/macOS.

#### `sqlite_query`
**Файл:** `crates/tool-runtime/src/tools/sqlite_inspect.rs` (константы `QUERY_NAME`, `QUERY_DESCRIPTION`) + Core/Local Storage.
**Что делает:** выполняет один ограниченный read-only SELECT: запрос оборачивается в `SELECT * FROM (<query>) LIMIT n+1`, проверяется `statement.readonly()`, параметры запрещены, результат — `columns`, `rows`, `rows_returned`, `truncated`, `result_limit_bytes`.

**Регистрация (константы и запись в registry):**
`crates/tool-runtime/src/registry.rs:428-431`
```rust
            (
                tools::sqlite_inspect::QUERY_NAME,
                tools::sqlite_inspect::QUERY_DESCRIPTION,
            ),
```
(регистрируется тем же циклом `registry.rs:419-439`.)

**Схема аргументов:**
`crates/tool-runtime/src/tools/sqlite_inspect.rs:131-141`
```rust
        Action::Query => {
            properties.insert(
                "query".into(),
                json!({"type":"string", "minLength":1, "maxLength":32768, "description":"One read-only SELECT query; query_only and SQLite authorizer enforce read-only access"}),
            );
            properties.insert(
                "limit".into(),
                json!({"type":"integer", "minimum":1, "maximum":100, "default":50}),
            );
            required.push("query");
        }
```
В манифесте: `"sqlite_query" => crate::tools::sqlite_inspect::input_schema(Action::Query)` (`manifest.rs:85-87`).

**Валидация аргументов:**
`crates/tool-runtime/src/tools/sqlite_inspect.rs:89-103`
```rust
        Action::Query => {
            let query = input.query.as_deref().unwrap_or_default().trim();
            if query.is_empty() {
                return Err(invalid(
                    tool_name,
                    "query requires a non-empty SELECT statement",
                ));
            }
            if input.table.is_some() {
                return Err(invalid(tool_name, "query does not accept table"));
            }
            if query.len() > 32 * 1024 {
                return Err(invalid(tool_name, "query exceeds the 32 KiB limit"));
            }
        }
```
и проверка `limit` (`sqlite_inspect.rs:106-110`): `limit must be between 1 and 100`, по умолчанию 50.

**Исполнение:**
`crates/evohime-local-storage/src/sqlite_inspection.rs:214-237`
```rust
    let query = query.trim().trim_end_matches(';').trim();
    if query.is_empty() || query.len() > MAX_QUERY_BYTES {
        return Err(SqliteInspectionError::InvalidRequest(format!(
            "query must contain 1 to {MAX_QUERY_BYTES} bytes"
        )));
    }
    let wrapped = format!("SELECT * FROM ({query}) LIMIT {}", row_limit + 1);
    let mut statement = connection.prepare(&wrapped)?;
    if !statement.readonly() {
        return Err(SqliteInspectionError::InvalidRequest(
            "only read-only SELECT queries are allowed".into(),
        ));
    }
    if statement.parameter_count() != 0 {
        return Err(SqliteInspectionError::InvalidRequest(
            "query parameters are not supported; use literal values".into(),
        ));
    }
    let column_count = statement.column_count();
    if column_count == 0 || column_count > MAX_COLUMNS {
        return Err(SqliteInspectionError::InvalidRequest(format!(
            "query must return between 1 and {MAX_COLUMNS} columns"
        )));
    }
```
Чтение строк и ограничение размера результата — `sqlite_inspection.rs:238-273`.
**Ошибки и таймауты:** `TIMEOUT = 12s` → `ToolError::TimedOut(12s)`; внутренний дедлайн 8s и отмена через `progress_handler` → `SQLite query exceeded the 8 second time limit` / `SQLite inspection was cancelled`; `only read-only SELECT queries are allowed` для не-SELECT; `query parameters are not supported; use literal values` для `?`/именованных параметров; ошибки SQLite — `SQLite inspection failed: …`.
**Sandbox / ограничения путей / whitelist:** read-only соединение, `query_only`, `trusted_schema = false`, авторизатор запрещает запись, ATTACH и функции чтения файлов (`readfile`, `writefile`, `load_extension`, `fts3_tokenizer`); обёртка `LIMIT n+1` даёт максимум 100 строк, размер результата ≤ 256 KiB (проверка на каждую строку), колонок ≤ 32, BLOB отдаётся как `blob_bytes` + hex-превью до 32 байт, текст ячейки ≤ 8 KiB.
**ОС:** Windows/Linux/macOS.

#### `logs_tail`
**Файл:** `crates/tool-runtime/src/tools/logs.rs` (константы `TAIL_NAME`, `TAIL_DESCRIPTION`, `TAIL_PERMISSIONS`, `TAIL_TIMEOUT`).
**Что делает:** читает последние `lines` строк лог-файла (по умолчанию 50), стримит файл по 16 KiB и держит в памяти только `VecDeque` нужных строк; возвращает текст, `lines_shown`, `total_lines`.

**Регистрация (константы и запись в registry):**
`crates/tool-runtime/src/registry.rs:898-904`
```rust
        // ======== Logs Operations ========
        registry.register(ToolDefinition {
            name: tools::logs::TAIL_NAME,
            description: tools::logs::TAIL_DESCRIPTION,
            permissions: tools::logs::TAIL_PERMISSIONS,
            timeout: tools::logs::TAIL_TIMEOUT,
        });
```

**Схема аргументов:**
`crates/tool-runtime/src/manifest.rs:521-524`
```rust
        "logs_tail" => object(
            serde_json::json!({"path":string("Workspace-relative log path"),"lines":integer()}),
            &["path"],
        ),
```

**Валидация аргументов:**
`crates/tool-runtime/src/tools/logs.rs:40-49`
```rust
#[derive(Debug, Deserialize)]
struct TailInput {
    path: String,
    #[serde(default = "default_lines")]
    lines: usize,
}

fn default_lines() -> usize {
    50
}
```
Структура без `deny_unknown_fields`, поэтому лишние поля игнорируются; `lines` ограничивается в исполнении через `min(MAX_TAIL_LINES)`.

**Исполнение:**
`crates/tool-runtime/src/tools/logs.rs:55-106`
```rust
pub async fn tail(ctx: &ToolContext, input: Value) -> Result<ToolResult, ToolError> {
    let opts: TailInput = serde_json::from_value(input).map_err(|e| ToolError::InvalidInput {
        tool: TAIL_NAME.to_string(),
        message: e.to_string(),
    })?;

    let file_path = ctx.sandbox()?.resolve_existing(&opts.path)?;

    let mut file = fs::File::open(&file_path)
        .await
        .map_err(|e| ToolError::Execution(format!("failed to read log file: {e}")))?;
    let requested_lines = opts.lines.min(MAX_TAIL_LINES);
    let mut read_buffer = [0_u8; 16 * 1024];
    let mut current_line = Vec::new();
    let mut tail = VecDeque::new();
    let mut tail_bytes = 0;
    let mut total_lines: usize = 0;
    loop {
        let read = file
            .read(&mut read_buffer)
            .await
            .map_err(|e| ToolError::Execution(format!("failed to read log file: {e}")))?;
        if read == 0 {
            break;
        }
        for byte in &read_buffer[..read] {
            if *byte == b'\n' {
                total_lines = total_lines.saturating_add(1);
                append_tail_line(&mut tail, &mut tail_bytes, &current_line, requested_lines);
                current_line.clear();
            } else if current_line.len() < MAX_TAIL_LINE_BYTES {
                current_line.push(*byte);
            }
        }
    }
    if !current_line.is_empty() {
        total_lines = total_lines.saturating_add(1);
        append_tail_line(&mut tail, &mut tail_bytes, &current_line, requested_lines);
    }
    let lines_shown = tail.len();
    let tail_content = tail.into_iter().collect::<Vec<_>>().join("\n");

    Ok(ToolResult {
        output: tail_content.clone(),
        structured: json!({
            "action": "tail",
            "path": opts.path,
            "lines_shown": lines_shown,
            "total_lines": total_lines
        }),
    })
}
```
**Ошибки и таймауты:** `TAIL_TIMEOUT = 10s` → `ToolError::TimedOut(10s)`; `InvalidInput` при неподходящем JSON (нет `path`); `NotFound`/`WorkspaceBoundaryDenied` от sandbox; `Execution` — `failed to read log file: …`.
**Sandbox / ограничения путей / whitelist:** путь только через `WorkspaceSandbox::resolve_existing`; лимиты `MAX_TAIL_LINES = 1_000`, `MAX_TAIL_LINE_BYTES = 64 KiB` на строку, `MAX_TAIL_OUTPUT_BYTES = 1 MiB` на весь вывод (старые строки вытесняются), невалидный UTF-8 заменяется через `from_utf8_lossy`.
**ОС:** Windows/Linux/macOS (перевод строки — `\n`, `\r` остаётся в конце строки).

#### `logs_grep`
**Файл:** `crates/tool-runtime/src/tools/logs.rs` (константы `GREP_NAME`, `GREP_DESCRIPTION`, `GREP_PERMISSIONS`, `GREP_TIMEOUT`).
**Что делает:** ищет литеральный шаблон в одном файле или рекурсивно в каталоге; в каталоге просматривает только текстовые расширения (`log`, `txt`, `json`, `yaml`, `yml`, `md`, `rs`, `ts`, `tsx`, `jsx`, `js`, `py`, `go`, `java`), пропускает скрытые каталоги. Поддерживает `case_insensitive` и `invert_match`; `context_lines` принимается, но контекст не добавляет.

**Регистрация (константы и запись в registry):**
`crates/tool-runtime/src/registry.rs:905-910`
```rust
        registry.register(ToolDefinition {
            name: tools::logs::GREP_NAME,
            description: tools::logs::GREP_DESCRIPTION,
            permissions: tools::logs::GREP_PERMISSIONS,
            timeout: tools::logs::GREP_TIMEOUT,
        });
```

**Схема аргументов:**
`crates/tool-runtime/src/manifest.rs:525-533`
```rust
        "logs_grep" => object(
            serde_json::json!({
                "pattern": string("Literal text to find"),
                "path": string("Optional file or directory"),
                "case_insensitive": {"type": "boolean"},
                "invert_match": {"type": "boolean"}
            }),
            &["pattern"],
        ),
```

**Валидация аргументов:**
`crates/tool-runtime/src/tools/logs.rs:132-143`
```rust
#[derive(Debug, Deserialize)]
struct GrepInput {
    pattern: String,
    #[serde(default)]
    path: Option<String>,
    #[serde(default)]
    case_insensitive: bool,
    #[serde(default)]
    invert_match: bool,
    #[serde(default, rename = "context_lines")]
    _context_lines: usize,
}
```
`deny_unknown_fields` отсутствует; `context_lines` читается, но не используется (поле `_context_lines`).

**Исполнение:**
`crates/tool-runtime/src/tools/logs.rs:149-223`
```rust
pub async fn grep(ctx: &ToolContext, input: Value) -> Result<ToolResult, ToolError> {
    let opts: GrepInput = serde_json::from_value(input).map_err(|e| ToolError::InvalidInput {
        tool: GREP_NAME.to_string(),
        message: e.to_string(),
    })?;

    let search_path = if let Some(p) = opts.path {
        ctx.sandbox()?.resolve_existing(&p)?
    } else {
        ctx.workspace_root.clone()
    };

    let mut matches = Vec::new();

    if search_path.is_file() {
        let content = read_bounded_text(&search_path, MAX_GREP_FILE_BYTES)
            .await
            .map_err(|error| ToolError::Execution(format!("failed to read file: {error}")))?;

        matches.extend(search_file(
            &content,
            &opts.pattern,
            opts.case_insensitive,
            opts.invert_match,
        ));
    } else if search_path.is_dir() {
        // Recursively search all files in directory
        search_directory(
            &search_path,
            &opts.pattern,
            opts.case_insensitive,
            opts.invert_match,
            &mut matches,
        )
        .await
        .map_err(|e| ToolError::Execution(format!("directory search failed: {e}")))?;
    }

    let truncated = matches.len() >= MAX_GREP_MATCHES;
    let result_text = if matches.is_empty() {
        "No matches found".to_string()
    } else {
        let mut output = String::new();
        for (index, entry) in matches.iter().take(MAX_GREP_MATCHES).enumerate() {
            if index > 0 {
                if output.len() >= MAX_GREP_OUTPUT_BYTES {
                    break;
                }
                output.push('\n');
            }
            if output.len() >= MAX_GREP_OUTPUT_BYTES {
                break;
            }
            for character in entry.chars() {
                if character.len_utf8() > MAX_GREP_OUTPUT_BYTES.saturating_sub(output.len()) {
                    break;
                }
                output.push(character);
            }
        }
        output
    };

    Ok(ToolResult {
        output: result_text,
        structured: json!({
            "action": "grep",
            "pattern": opts.pattern,
            "matches_count": matches.len(),
            "truncated": truncated,
            "case_insensitive": opts.case_insensitive,
            "invert_match": opts.invert_match
        }),
    })
}
```
**Ошибки и таймауты:** `GREP_TIMEOUT = 30s` → `ToolError::TimedOut(30s)`; `InvalidInput` при отсутствии `pattern`; `NotFound`/`WorkspaceBoundaryDenied` при плохом `path`; `Execution` — `failed to read file: …` (файл > 4 MiB даёт `log file exceeds 4 MiB grep limit`) и `directory search failed: …`; ошибки чтения отдельных файлов в каталоге игнорируются.
**Sandbox / ограничения путей / whitelist:** путь резолвится через `WorkspaceSandbox`, без `path` поиск идёт от `ctx.workspace_root`. Лимиты: файл ≤ 4 MiB, совпадений ≤ 1000, строка ≤ 16 KiB символов, вывод ≤ 1 MiB, скрытые каталоги (имя с `.`) не обходятся, каталоги не фильтруются по списку генерируемых (в отличие от `grep`, фильтр только по расширению и скрытости).
**ОС:** Windows/Linux/macOS.

## 4. Запуск команд и скриптов

#### `bash`

**Файл:** `crates/tool-runtime/src/tools/shell.rs` (модуль называется `shell`, но tool id — `bash`)

**Что делает:** выполняет одну программу напрямую, без командной оболочки: `program` + `args` (или legacy `command`, который разбивается по пробелам). Рабочий каталог ограничен workspace, окружение вычищено, вывод ограничен, есть таймаут и кооперативная отмена. Профиль исполнения — `restricted-process-v1` (Windows: Job Object, сеть `deny`).

**Регистрация (константы и запись в registry):**
```rust
// crates/tool-runtime/src/tools/shell.rs:18-28
/// Registry identifier for direct program execution.
pub const NAME: &str = "bash";
/// Short user-facing summary shown in tool catalogs.
pub const DESCRIPTION: &str = "Execute a command or program directly inside the workspace. Prefer typed cargo_* / git_* tools when they match the task.";
/// Permission required before a process may be started.
pub const PERMISSIONS: &[Permission] = &[Permission::ShellExecute];
/// Maximum execution deadline accepted by the registry for `bash`.
pub const TIMEOUT: Duration =
    Duration::from_millis(crate::execution_policy_profiles::MAX_TIMEOUT_MS);
const DEFAULT_TIMEOUT_MS: u64 = 60_000;
const MAX_OUTPUT: usize = 1024 * 1024;
```
```rust
// crates/tool-runtime/src/registry.rs:488-493
        registry.register(ToolDefinition {
            name: tools::shell::NAME,
            description: tools::shell::DESCRIPTION,
            permissions: tools::shell::PERMISSIONS,
            timeout: tools::shell::TIMEOUT,
        });
```

**Схема аргументов:**
```rust
// crates/tool-runtime/src/manifest.rs:487-502
        "bash" => serde_json::json!({
            "type": "object",
            "properties": {
                "program": string("Executable name or path (preferred over legacy command); launched directly without a shell"),
                "command": string("Legacy single command string (e.g. 'cargo test' or 'cd dir && cargo test'); prefer program + args"),
                "args": {"type": "array", "items": {"type": "string"}},
                "cwd": string("Working directory"),
                "timeout_ms": integer()
            },
            "required": [],
            "anyOf": [
                {"required": ["program"]},
                {"required": ["command"]}
            ],
            "additionalProperties": false
        }),
```
Дополнительно к схеме registry подмешивает `dry_run` (`crates/tool-runtime/src/manifest.rs:581-608`), а `bash` входит в `DRY_RUN_TOOLS` (`crates/tool-runtime/src/registry.rs:273-289`): при `dry_run: true` вызов не исполняется и возвращается превью (`crates/tool-runtime/src/registry.rs:303-334`).

**Валидация аргументов:**
```rust
// crates/tool-runtime/src/tools/shell.rs:56-78
    let input: Input = serde_json::from_value(value).map_err(|e| ToolError::InvalidInput {
        tool: NAME.into(),
        message: e.to_string(),
    })?;
    let (program, args, cwd) =
        resolve_invocation_from_input(&input).ok_or_else(|| ToolError::InvalidInput {
            tool: NAME.into(),
            message: "program or command is required".into(),
        })?;
    let resolved =
        ExecutionPolicyProfile::resolve(NAME).map_err(|error| ToolError::InvalidInput {
            tool: NAME.into(),
            message: error.to_string(),
        })?;
    validate_process_egress(&program, &args).map_err(|error| ToolError::InvalidInput {
        tool: NAME.into(),
        message: error.to_string(),
    })?;
    let sandbox = ctx.sandbox()?;
    let cwd = match cwd.as_deref() {
        Some(path) => sandbox.resolve_existing(path)?,
        None => sandbox.root().to_path_buf(),
    };
```
Разбор входа (в том числе legacy `cd dir && ...`):
```rust
// crates/tool-runtime/src/tools/shell.rs:258-281
fn resolve_invocation_from_input(input: &Input) -> Option<(String, Vec<String>, Option<String>)> {
    if let Some(program) = input.program.clone() {
        return Some((
            program.clone(),
            inject_codex_model(&program, input.args.clone()),
            input.cwd.clone(),
        ));
    }
    let command = input.command.as_deref()?;
    let (cwd, command) = if let Some((prefix, rest)) = command.split_once("&&") {
        let prefix = prefix.trim();
        if let Some(path) = prefix.strip_prefix("cd ") {
            (Some(path.trim().trim_matches('"').to_string()), rest.trim())
        } else {
            (None, command)
        }
    } else {
        (None, command)
    };
    let mut parts = command.split_whitespace();
    let program = parts.next()?.to_string();
    let args = parts.map(ToString::to_string).collect::<Vec<_>>();
    Some((program.clone(), inject_codex_model(&program, args), cwd))
}
```

**Исполнение:**
```rust
// crates/tool-runtime/src/tools/shell.rs:159-234
pub(crate) async fn run_bounded_process(
    ctx: &ToolContext,
    program: &str,
    args: &[String],
    cwd: std::path::PathBuf,
    duration: Duration,
    resolved: &ResolvedExecutionProfile,
    cancellation: CancellationToken,
) -> Result<BoundedRun, ToolError> {
    let mut command = Command::new(program);
    command
        .args(args)
        .current_dir(cwd.clone())
        .kill_on_drop(true)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    apply_environment(&mut command);
    let mut child = command
        .spawn()
        .map_err(|e| ToolError::Execution(format!("spawn failed: {e}")))?;
    let _process_guard = ProcessGuard::attach(&child, resolved)
        .map_err(|e| ToolError::Execution(format!("execution backend unavailable: {e}")))?;

    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| ToolError::Execution("missing stdout pipe".into()))?;
    let stderr = child
        .stderr
        .take()
        .ok_or_else(|| ToolError::Execution("missing stderr pipe".into()))?;

    let progress = ctx.progress_tx.clone();
    let stdout_task = tokio::spawn(pump_stream(stdout, "stdout", progress.clone()));
    let stderr_task = tokio::spawn(pump_stream(stderr, "stderr", progress));

    let status = select! {
        _ = cancellation.cancelled() => {
            let _ = child.start_kill();
            let _ = stdout_task.await;
            let _ = stderr_task.await;
            return Err(ToolError::Execution("tool cancelled".into()));
        }
        result = timeout(duration, child.wait()) => {
            result
                .map_err(|_| ToolError::TimedOut(duration))?
                .map_err(|e| ToolError::Execution(format!("process failed: {e}")))?
        }
    };
    #[cfg(windows)]
    drop(_process_guard);

    let stdout_text = stdout_task
        .await
        .map_err(|e| ToolError::Execution(format!("stdout join: {e}")))?;
    let stderr_text = stderr_task
        .await
        .map_err(|e| ToolError::Execution(format!("stderr join: {e}")))?;

    let stdout = stdout_text
        .chars()
        .take(resolved.profile.max_output_bytes)
        .collect::<String>();
    let stderr = stderr_text
        .chars()
        .take(resolved.profile.max_output_bytes)
        .collect::<String>();
    Ok(BoundedRun {
        program: program.to_owned(),
        cwd,
        stdout,
        stderr,
        exit_code: status.code(),
    })
}
```
Сборка `ToolResult` (структурированный выход):
```rust
// crates/tool-runtime/src/tools/shell.rs:96-132
    let output = format!(
        "program: {}\ncwd: {}\nexit_code: {}\nstdout:\n{}\nstderr:\n{}",
        run_program,
        run_cwd.display(),
        exit_code
            .map(|code| code.to_string())
            .unwrap_or_else(|| "terminated".to_string()),
        if stdout.is_empty() {
            "<empty>"
        } else {
            &stdout
        },
        if stderr.is_empty() {
            "<empty>"
        } else {
            &stderr
        }
    );
    let ok = exit_code == Some(0);
    Ok(ToolResult {
        output,
        structured: json!({
            "program": run_program,
            "cwd": run_cwd.display().to_string(),
            "stdout": stdout,
            "stderr": stderr,
            "exit_code": exit_code,
            "timed_out": false,
            "ok": ok,
            "resolved_profile": {
                "profile_id": resolved.profile.profile_id,
                "version": resolved.profile.version,
                "hash": resolved.profile_hash,
                "backend": resolved.backend
            }
        }),
    })
```

**Ошибки и таймауты:** `InvalidInput` — битый JSON, нет `program`/`command`, отклонённый профиль, запрещённая программа/egress; `WorkspaceBoundaryDenied` — `cwd` вне workspace; `NotFound` — `cwd` не существует; `TimedOut(duration)` — истёк дедлайн; `Execution("tool cancelled")` — сработала отмена; `Execution("spawn failed: ...")`, `Execution("missing stdout/stderr pipe")`, `Execution("process failed: ...")`. Дедлайн по умолчанию 60 000 мс (`DEFAULT_TIMEOUT_MS`), максимум 300 000 мс (`MAX_TIMEOUT_MS`), запрошенное значение обрезается профилем: `resolved.timeout(Some(ms))` (`crates/tool-runtime/src/execution_policy_profiles.rs:366-375`). Ненулевой код возврата — не ошибка: `ok: false`, `timed_out: false`, а `exit_code: null` означает «убит сигналом».

**Sandbox / ограничения путей / whitelist команд / env:** whitelist программ здесь отрицательный: `validate_process_egress` → `validate_program_name` запрещает имена с `/` и `\` и целый список интерпретаторов/оболочек (`cmd`, `powershell`, `pwsh`, `sh`, `bash`, `zsh`, `fish`, `wsl`, `python*`, `py`, `node`, `npm`, `npx`, `uv`, `uvx`, `perl`, `ruby`, `php`, `wscript`, `cscript`, `mshta`, `rundll32`) — `crates/tool-runtime/src/execution_policy_profiles.rs:201-248`. Дополнительно запрещены сетевые клиенты (`curl`, `wget`, `aria2c`, `ftp`, `sftp`, `scp`, `ssh`, `nc`, `ncat`, `netcat`, `socat`, `cloudflared`, `ngrok`, `frpc`, `chisel`, `rclone`) и комбинация «секретный источник + признак выгрузки» (`.env`, `.ssh/`, `id_rsa`, `id_ed25519`, `.aws/credentials`, `.config/solana/`, `keystore`, `mnemonic`, `seed phrase`, `private|secret|mnemonic|seed|key|pass` вместе с `http://`, `https://`, `--data`, `--upload`, `upload`, `-x post`, `-x put`, `"post"`, `'post'`, `--remote`, `.trycloudflare.com`) — `crates/tool-runtime/src/execution_policy_profiles.rs:256-364`. Shell-композиция запрещена по конструкции: аргументы передаются списком, `sh -c`/`cmd /c` недоступны, а `&&` разбирается только как префикс `cd`. Рабочий каталог: `sandbox.resolve_existing(path)` — канонизация внутри корня, иначе `WorkspaceBoundaryDenied`; при отсутствии `cwd` берётся корень workspace (`crates/tool-runtime/src/sandbox.rs:32-96`). Вывод: построчный сбор по 1 MiB на поток (`MAX_OUTPUT`), затем обрезка до `profile.max_output_bytes` (тоже 1 MiB); stdin — `Stdio::null()`; `kill_on_drop(true)` и Job Object с `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE` (`crates/tool-runtime/src/execution_policy_profiles.rs:448-505`). Env: `apply_environment` → `shell_env::apply_scrubbed_env` — `env_clear()` и только allow-list (`path`, `pathext`, `systemroot`, `windir`, `comspec`, `temp`, `tmp`, `tmpdir`, `userprofile`, `homedrive`, `homepath`, `home`, `username`, `user`, `logname`, `appdata`, `localappdata`, `programdata`, `programfiles`, `programfiles(x86)`, `number_of_processors`, `processor_architecture`, `processor_identifier`, `os`, `systemdrive`, `lang`, `language`, `lc_all`, `lc_ctype`, `lc_messages`, `term`, `colorterm`, `tz`, `no_color`, `force_color`, `http_proxy`, `https_proxy`, `all_proxy`, `no_proxy`, `cargo_home`, `rustup_home`, `cargo`, `rustc`, `codex_model`), плюс расширение через `EVOHIME_SHELL_ENV_ALLOW` и режим `EVOHIME_SHELL_INHERIT_ENV=1`; секретные имена (`database_url`, `pgpassword`, `github_token`, `gh_token`, `npm_token`, `evohime_api_token`, префиксы `literouter_`, `openai_`, `anthropic_`, `aws_secret`, `aws_access_key`, `evohime_embedding_api`, подстроки `api_key`, `apikey`, `secret`, `password`, `passwd`, `token`, `credential`, `private_key`, `auth_key`) вычищаются даже в режиме inherit (`crates/tool-runtime/src/shell_env.rs:14-161`).

**ОС:** любая; ядро запрета не зависит от ОС, но платформенные особенности разные: на Windows назначается Job Object (`backend: windows_job_object`, `sandbox_required: true`), на Unix — `portable`.

#### `shell`

**Файл:** `crates/tool-runtime/src/tools/command_shell.rs`

**Что делает:** принимает строку командной строки и исполняет её через платформенный shell: PowerShell на Windows (`pwsh`, затем `powershell`) или `sh` на Unix. Сам текст команды сохраняется в уникальный временный скрипт, поэтому запуск остаётся прямой парой «интерпретатор + файл», а не вложенной shell-строкой. Скрипт удаляется после прогона в любом исходе.

**Регистрация (константы и запись в registry):**
```rust
// crates/tool-runtime/src/tools/command_shell.rs:24-40
/// Registry identifier for the cross-platform shell runner.
pub const NAME: &str = "shell";
/// Short user-facing summary shown in tool catalogs on Windows.
#[cfg(windows)]
pub const DESCRIPTION: &str = "Execute a PowerShell command line inside the workspace (pwsh, or Windows PowerShell); pipelines, variables and loops use PowerShell syntax. Prefer bash or typed cargo_*/git_* tools for a single direct program.";
/// Short user-facing summary shown in tool catalogs on Unix-like systems.
#[cfg(not(windows))]
pub const DESCRIPTION: &str = "Execute a sh command line inside the workspace; pipelines, variables and loops use POSIX shell syntax. Prefer bash or typed cargo_*/git_* tools for a single direct program.";
/// Permission required before the platform shell may be started.
pub const PERMISSIONS: &[Permission] = &[Permission::ShellExecute];
/// Maximum execution deadline accepted by the registry for `shell`.
pub const TIMEOUT: Duration = Duration::from_millis(MAX_TIMEOUT_MS);
/// Maximum size of a command accepted by this tool.
pub const MAX_COMMAND_BYTES: usize = 64 * 1024;

/// Default execution deadline when the caller does not set `timeout_ms`.
const DEFAULT_TIMEOUT_MS: u64 = 60_000;
```
```rust
// crates/tool-runtime/src/registry.rs:494-499
        registry.register(ToolDefinition {
            name: tools::command_shell::NAME,
            description: tools::command_shell::DESCRIPTION,
            permissions: tools::command_shell::PERMISSIONS,
            timeout: tools::command_shell::TIMEOUT,
        });
```

**Схема аргументов:**
```rust
// crates/tool-runtime/src/manifest.rs:503-510
        "shell" => object(
            serde_json::json!({
                "command": string("Command line for the platform shell: PowerShell on Windows, sh on Unix. Pipelines, variables and loops use that shell's syntax"),
                "cwd": string("Optional workspace-relative working directory"),
                "timeout_ms": {"type":"integer","minimum":1,"maximum":crate::execution_policy_profiles::MAX_TIMEOUT_MS,"description":"Execution deadline in milliseconds (default 60000, maximum 300000)"}
            }),
            &["command"],
        ),
```
Структура входа:
```rust
// crates/tool-runtime/src/tools/command_shell.rs:42-47
#[derive(Deserialize)]
struct Input {
    command: String,
    cwd: Option<String>,
    timeout_ms: Option<u64>,
}
```

**Валидация аргументов:**
```rust
// crates/tool-runtime/src/tools/command_shell.rs:119-157
    let input: Input = serde_json::from_value(value).map_err(|e| ToolError::InvalidInput {
        tool: NAME.into(),
        message: e.to_string(),
    })?;
    if input.command.trim().is_empty() {
        return Err(ToolError::InvalidInput {
            tool: NAME.into(),
            message: "command must not be empty".into(),
        });
    }
    if input.command.len() > MAX_COMMAND_BYTES {
        return Err(ToolError::InvalidInput {
            tool: NAME.into(),
            message: format!("command exceeds the {MAX_COMMAND_BYTES}-byte limit"),
        });
    }
    if input.command.contains('\0') {
        return Err(ToolError::InvalidInput {
            tool: NAME.into(),
            message: "command must not contain NUL bytes".into(),
        });
    }
    validate_script_arguments(std::slice::from_ref(&input.command)).map_err(|error| {
        ToolError::InvalidInput {
            tool: NAME.into(),
            message: error.to_string(),
        }
    })?;
    let resolved =
        ExecutionPolicyProfile::resolve(NAME).map_err(|error| ToolError::InvalidInput {
            tool: NAME.into(),
            message: error.to_string(),
        })?;

    let sandbox = ctx.sandbox()?;
    let cwd = strip_windows_verbatim_prefix(&match input.cwd.as_deref() {
        Some(path) => sandbox.resolve_existing(path)?,
        None => sandbox.root().to_path_buf(),
    });
```
Дополнительно registry делит команду на отдельные statements и применяет строжайшее решение по каждому (правило, выписанное на одну программу, не «прячет» команды, прицепленные через `;`, `|`, `&&`):
```rust
// crates/tool-runtime/src/registry.rs:1650-1667
        if name != tools::command_shell::NAME {
            return decision;
        }
        let mut statements = tools::command_shell::policy_statements(subject);
        statements.sort_unstable();
        statements.dedup();
        for statement in statements
            .iter()
            .filter(|statement| statement.as_str() != subject)
        {
            decision = strictest_decision(
                decision,
                self.permissions
                    .check_scoped_with_subject(permission, check, statement)
                    .await,
            );
        }
        decision
```

**Исполнение:**
```rust
// crates/tool-runtime/src/tools/command_shell.rs:159-178
    let script = ScriptGuard::write(&input.command)?;
    let script_display = script.path().display().to_string();
    let mut invocation: Vec<String> = PLATFORM_SHELL
        .launcher_flags
        .iter()
        .map(ToString::to_string)
        .collect();
    invocation.push(script_display.clone());

    let result = run_first_available(
        ctx,
        &invocation,
        cwd,
        resolved.timeout(Some(input.timeout_ms.unwrap_or(DEFAULT_TIMEOUT_MS))),
        &resolved,
        cancellation,
    )
    .await;
    drop(script);
    let (shell_name, run) = result?;
```
```rust
// crates/tool-runtime/src/tools/command_shell.rs:433-463
async fn run_first_available(
    ctx: &ToolContext,
    invocation: &[String],
    cwd: PathBuf,
    duration: Duration,
    resolved: &crate::execution_policy_profiles::ResolvedExecutionProfile,
    cancellation: CancellationToken,
) -> Result<(&'static str, BoundedRun), ToolError> {
    let mut spawn_error: Option<ToolError> = None;
    for candidate in PLATFORM_SHELL.candidates {
        match run_bounded_process(
            ctx,
            &resolve_on_path(candidate),
            invocation,
            cwd.clone(),
            duration,
            resolved,
            cancellation.clone(),
        )
        .await
        {
            Ok(run) => return Ok((*candidate, run)),
            Err(ToolError::Execution(message)) if message.starts_with("spawn failed") => {
                spawn_error = Some(ToolError::Execution(message));
            }
            Err(error) => return Err(error),
        }
    }
    Err(spawn_error
        .unwrap_or_else(|| ToolError::Execution("no platform shell found on PATH".into())))
}
```
Генерация временного скрипта (UTF-8 BOM только для PowerShell, пролог/эпилог выравнивают коды возврата и кодировку):
```rust
// crates/tool-runtime/src/tools/command_shell.rs:234-247
fn script_body(command: &str) -> Vec<u8> {
    let mut body = String::with_capacity(command.len() + PROLOGUE.len() + EPILOGUE.len() + 1);
    body.push_str(PROLOGUE);
    body.push_str(command);
    if !command.ends_with('\n') {
        body.push('\n');
    }
    body.push_str(EPILOGUE);
    let mut bytes = Vec::with_capacity(body.len() + 3);
    #[cfg(windows)]
    bytes.extend_from_slice(b"\xEF\xBB\xBF");
    bytes.extend_from_slice(body.as_bytes());
    bytes
}
```
```rust
// crates/tool-runtime/src/tools/command_shell.rs:410-423
impl Drop for ScriptGuard {
    fn drop(&mut self) {
        // The command text may carry values the task works with, so a locked
        // file is retried briefly instead of being left in the temp directory.
        for delay in RELEASE_RETRY_DELAYS {
            match std::fs::remove_file(&self.path) {
                Ok(()) => return,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => return,
                Err(_) => std::thread::sleep(*delay),
            }
        }
        let _ = std::fs::remove_file(&self.path);
    }
}
```

**Ошибки и таймауты:** `InvalidInput` — пустая команда, > 64 KiB, NUL-байт, сработавший egress-фильтр, невалидный профиль; `WorkspaceBoundaryDenied` — `cwd` вне workspace; `NotFound` — `cwd` не существует; `TimedOut(duration)` — истёк дедлайн (по умолчанию 60 000 мс, максимум 300 000 мс; запрос обрезается профилем); `Execution("tool cancelled")` — отмена; `Execution("script create failed: ...")` / `"script write failed: ..."`; `Execution("spawn failed: ...")` / `"no platform shell found on PATH"`, если не нашлось ни `pwsh`, ни `powershell` (на Unix — `sh`). Ненулевой код — структурный успех с `ok: false`; PowerShell-эпилог возвращает `$LASTEXITCODE` или 1, поэтому «последняя команда упала» не выглядит как успех, а ANSI-раскраска ошибок парсера вырезается (`plain_text`, Windows).

**Sandbox / ограничения путей / whitelist команд / env:** allow-list программ жёстко зашит в compile-time константу; содержимое команды не может выбрать интерпретатор:
```rust
// crates/tool-runtime/src/tools/command_shell.rs:59-81
#[cfg(windows)]
const PLATFORM_SHELL: ShellSpec = ShellSpec {
    candidates: &["pwsh", "powershell"],
    // The execution-policy flag is scoped to this one process: the generated
    // script is a local temporary file, and a machine without `pwsh` must not
    // fail only because Windows PowerShell keeps its default `Restricted`
    // policy. A Group-Policy-enforced policy still takes precedence.
    launcher_flags: &[
        "-NoProfile",
        "-NonInteractive",
        "-ExecutionPolicy",
        "Bypass",
        "-File",
    ],
    script_extension: "ps1",
};

#[cfg(not(windows))]
const PLATFORM_SHELL: ShellSpec = ShellSpec {
    candidates: &["sh"],
    launcher_flags: &[],
    script_extension: "sh",
};
```
Композиция разрешена только внутри самого скрипта (это и есть назначение инструмента), но не как вложение shell-строки: запуск — `run_bounded_process` с аргументом-путём к файлу. Рабочий каталог канонизируется внутри workspace (`sandbox.resolve_existing`), иначе `WorkspaceBoundaryDenied`; `\\?\`-префикс снимается, потому что PowerShell отвергает такие пути с `SecurityError`. Временный скрипт пишется в системный temp, уникальным именем `evohime-shell-<uuid>.ps1|.sh`, с `create_new(true)` и правами `0600` на Unix; путь вне workspace, но файл удаляется через `Drop` с 4 повторами (10/25/50/100 мс) на случай блокировки Windows. Вывод: тот же сбор по 1 MiB на поток + обрезка до `profile.max_output_bytes`; stdin закрыт; таймаут и отмена убивают дерево процессов (Job Object на Windows). Env: тот же вычищенный allow-list из `shell_env` (см. `bash`), пользовательское окружение из входа не принимается (`reject_user_environment`, `crates/tool-runtime/src/execution_policy_profiles.rs:384-394`).

**ОС:** Windows — PowerShell (`pwsh`, затем `powershell`) с флагами `-NoProfile -NonInteractive -ExecutionPolicy Bypass -File` и прологом/эпилогом для UTF-8, `$LASTEXITCODE` и плейн-текста; Unix — `sh` без флагов, пролог и эпилог пустые.

#### `run_script`

**Файл:** `crates/tool-runtime/src/tools/script.rs`

**Что делает:** запускает уже существующий файл скрипта внутри workspace через интерпретатор из закрытого allow-list (`powershell`, `python`, `node`). Скрипт передаётся только как путь к файлу — inline-код запрещён, поэтому содержимое остаётся аудируемым артефактом workspace.

**Регистрация (константы и запись в registry):**
```rust
// crates/tool-runtime/src/tools/script.rs:11-21
/// Registry identifier for workspace script execution.
pub const NAME: &str = "run_script";
/// Short user-facing summary shown in tool catalogs.
pub const DESCRIPTION: &str = "Run a workspace script with an allow-listed interpreter (PowerShell, Python or Node); the script file must already exist in the workspace";
/// Permission required before a script interpreter may be started.
pub const PERMISSIONS: &[Permission] = &[Permission::ScriptExecute];
/// Maximum execution deadline accepted by the registry for `run_script`.
pub const TIMEOUT: Duration =
    Duration::from_millis(crate::execution_policy_profiles::MAX_TIMEOUT_MS);
/// Maximum size of a script file this tool will execute.
pub const MAX_SCRIPT_BYTES: u64 = 1024 * 1024;
```
```rust
// crates/tool-runtime/src/registry.rs:500-505
        registry.register(ToolDefinition {
            name: tools::script::NAME,
            description: tools::script::DESCRIPTION,
            permissions: tools::script::PERMISSIONS,
            timeout: tools::script::TIMEOUT,
        });
```

**Схема аргументов:**
```rust
// crates/tool-runtime/src/manifest.rs:511-520
        "run_script" => object(
            serde_json::json!({
                "interpreter": {"type":"string","enum":crate::tools::script::interpreter_ids(),"description":"Interpreter to run the script with"},
                "script": string("Workspace-relative path to the script file"),
                "args": {"type":"array","items":{"type":"string"},"description":"Extra arguments passed to the script"},
                "cwd": string("Optional workspace-relative working directory"),
                "timeout_ms": integer()
            }),
            &["interpreter", "script"],
        ),
```
Структура входа:
```rust
// crates/tool-runtime/src/tools/script.rs:74-82
#[derive(Deserialize)]
struct Input {
    interpreter: String,
    script: String,
    #[serde(default)]
    args: Vec<String>,
    cwd: Option<String>,
    timeout_ms: Option<u64>,
}
```

**Валидация аргументов:**
```rust
// crates/tool-runtime/src/tools/script.rs:102-151
    let input: Input = serde_json::from_value(value).map_err(|e| ToolError::InvalidInput {
        tool: NAME.into(),
        message: e.to_string(),
    })?;
    let spec = interpreter_spec(&input.interpreter).ok_or_else(|| ToolError::InvalidInput {
        tool: NAME.into(),
        message: format!(
            "interpreter must be one of: {}",
            INTERPRETERS
                .iter()
                .map(|spec| spec.id)
                .collect::<Vec<_>>()
                .join(", ")
        ),
    })?;
    validate_script_args(spec, &input.args)?;
    let resolved =
        ExecutionPolicyProfile::resolve(NAME).map_err(|error| ToolError::InvalidInput {
            tool: NAME.into(),
            message: error.to_string(),
        })?;

    let script_path = resolve_workspace_script(ctx, &input.script)?;
    let metadata =
        tokio::fs::metadata(&script_path)
            .await
            .map_err(|error| ToolError::NotFound {
                tool: NAME.into(),
                path: input.script.clone(),
                hint: format!("script file is not readable: {error}"),
            })?;
    if !metadata.is_file() {
        return Err(ToolError::InvalidInput {
            tool: NAME.into(),
            message: format!("script path is not a file: {}", input.script),
        });
    }
    if metadata.len() > MAX_SCRIPT_BYTES {
        return Err(ToolError::InvalidInput {
            tool: NAME.into(),
            message: format!(
                "script exceeds the {MAX_SCRIPT_BYTES}-byte limit; split it into smaller files"
            ),
        });
    }

    let cwd = strip_windows_verbatim_prefix(&match input.cwd.as_deref() {
        Some(path) => resolve_workspace_script(ctx, path)?,
        None => ctx.sandbox()?.root().to_path_buf(),
    });
```
Запрет inline-переключателей:
```rust
// crates/tool-runtime/src/tools/script.rs:276-291
fn is_forbidden_switch(spec: &InterpreterSpec, arg: &str) -> bool {
    let trimmed = arg.trim();
    let Some(rest) = trimmed
        .strip_prefix('-')
        .or_else(|| trimmed.strip_prefix('/'))
    else {
        return false;
    };
    let name = rest
        .split(['=', ':'])
        .next()
        .unwrap_or_default()
        .trim_start_matches('-')
        .to_ascii_lowercase();
    spec.forbidden_flags.contains(&name.as_str())
}
```
Проверка уже собранной команды перед запуском (интерпретатор обязан быть из allow-list, хвост аргументов — без запрещённых флагов, плюс egress-фильтр):
```rust
// crates/tool-runtime/src/tools/script.rs:298-335
fn validate_invocation(
    spec: &InterpreterSpec,
    program: &str,
    args: &[String],
) -> Result<(), ToolError> {
    let stem = std::path::Path::new(program)
        .file_stem()
        .and_then(|value| value.to_str())
        .unwrap_or(program);
    if !spec
        .candidates
        .iter()
        .any(|candidate| candidate.eq_ignore_ascii_case(stem))
    {
        return Err(ToolError::InvalidInput {
            tool: NAME.into(),
            message: format!(
                "interpreter {} must be resolved from the allow-list",
                spec.id
            ),
        });
    }
    let user_tail = if args.len() >= spec.launcher_flags.len()
        && args
            .iter()
            .zip(spec.launcher_flags.iter())
            .all(|(arg, flag)| arg.eq_ignore_ascii_case(flag))
    {
        &args[spec.launcher_flags.len()..]
    } else {
        args
    };
    validate_script_args(spec, user_tail)?;
    validate_script_arguments(args).map_err(|error| ToolError::InvalidInput {
        tool: NAME.into(),
        message: error.to_string(),
    })
}
```

**Исполнение:**
```rust
// crates/tool-runtime/src/tools/script.rs:153-173
    let script_display = strip_windows_verbatim_prefix(&script_path)
        .display()
        .to_string();
    let mut invocation: Vec<String> = spec
        .launcher_flags
        .iter()
        .map(ToString::to_string)
        .collect();
    invocation.push(script_display.clone());
    invocation.extend(input.args.iter().cloned());

    let (program, run) = run_first_available(
        ctx,
        spec,
        &invocation,
        cwd,
        resolved.timeout(input.timeout_ms),
        &resolved,
        cancellation,
    )
    .await?;
```
```rust
// crates/tool-runtime/src/tools/script.rs:361-394
async fn run_first_available(
    ctx: &ToolContext,
    spec: &InterpreterSpec,
    invocation: &[String],
    cwd: PathBuf,
    duration: Duration,
    resolved: &crate::execution_policy_profiles::ResolvedExecutionProfile,
    cancellation: CancellationToken,
) -> Result<(String, crate::tools::shell::BoundedRun), ToolError> {
    let mut last_error: Option<ToolError> = None;
    for candidate in spec.candidates {
        let program = resolve_on_path(candidate);
        validate_invocation(spec, &program, invocation)?;
        match run_bounded_process(
            ctx,
            &program,
            invocation,
            cwd.clone(),
            duration,
            resolved,
            cancellation.clone(),
        )
        .await
        {
            Ok(run) => return Ok((program, run)),
            Err(ToolError::Execution(message)) if message.starts_with("spawn failed") => {
                last_error = Some(ToolError::Execution(message));
                continue;
            }
            Err(error) => return Err(error),
        }
    }
    Err(last_error.unwrap_or_else(|| ToolError::Execution("no interpreter candidate".into())))
}
```
Разрешение пути строго внутри workspace, без «угадывания» по суффиксу:
```rust
// crates/tool-runtime/src/tools/script.rs:224-245
fn resolve_workspace_script(ctx: &ToolContext, path: &str) -> Result<PathBuf, ToolError> {
    use crate::revision_safe_workspace_files::{resolve_logical, RevisionError};

    match resolve_logical(ctx, path, false) {
        Ok((_, _, resolved)) => Ok(resolved),
        Err(RevisionError::Escape) => Err(ToolError::WorkspaceBoundaryDenied(
            Permission::FilesystemRead,
        )),
        Err(RevisionError::InvalidPath) => Err(ToolError::InvalidInput {
            tool: NAME.into(),
            message: format!("script path must be workspace-relative: {path}"),
        }),
        Err(RevisionError::Io(error)) if error.kind() == std::io::ErrorKind::NotFound => {
            Err(ToolError::NotFound {
                tool: NAME.into(),
                path: path.to_owned(),
                hint: "script file does not exist in the workspace".into(),
            })
        }
        Err(error) => Err(ToolError::Execution(error.to_string())),
    }
}
```

**Ошибки и таймауты:** `InvalidInput` — неизвестный интерпретатор (сообщение перечисляет допустимые), запрещённый флаг, скрипт не файл, скрипт больше 1 MiB (`MAX_SCRIPT_BYTES`), путь не workspace-relative, сработавший egress-фильтр; `WorkspaceBoundaryDenied(FilesystemRead)` — путь вне workspace; `NotFound` — скрипт или `cwd` не найден; `TimedOut(duration)` — дедлайн (по умолчанию 300 000 мс из профиля, если `timeout_ms` не задан, запрос обрезается профилем); `Execution("tool cancelled")` — отмена; `Execution("spawn failed: ...")` / `"no interpreter candidate"`, если ни один кандидат не найдётся в PATH. Ненулевой код — структурный успех с `ok: false`.

**Sandbox / ограничения путей / whitelist команд / env:** реальный allow-list интерпретаторов с запрещёнными переключателями:
```rust
// crates/tool-runtime/src/tools/script.rs:36-67
const INTERPRETERS: &[InterpreterSpec] = &[
    InterpreterSpec {
        id: "powershell",
        candidates: &["pwsh", "powershell"],
        launcher_flags: &["-NoProfile", "-NonInteractive", "-File"],
        forbidden_flags: &["command", "c", "encodedcommand", "enc", "e", "ec", "file"],
    },
    InterpreterSpec {
        id: "python",
        candidates: &["python", "python3", "py"],
        launcher_flags: &[],
        forbidden_flags: &["c", "m"],
    },
    InterpreterSpec {
        id: "node",
        candidates: &["node"],
        launcher_flags: &[],
        forbidden_flags: &[
            "e",
            "p",
            "eval",
            "print",
            "input-type",
            "i",
            "r",
            "require",
            "import",
            "loader",
            "experimental-loader",
        ],
    },
];
```
Скрипт и `cwd` разрешаются только внутри workspace: `resolve_workspace_script` идёт через `resolve_logical(..., false)` и, в отличие от read-only файловых инструментов, никогда не восстанавливает путь по уникальному суффиксу (запуск «угаданного» файла хуже чистого отказа); `cwd` по умолчанию — корень workspace. Бинарник интерпретатора берётся только из закрытого allow-list и резолвится по PATH (`resolve_on_path`, с суффиксом `.exe` на Windows), а не из входа. Shell-композиции нет: запуск — прямой `программа + аргументы`, где аргумент-скрипт это путь к файлу. Вывод ограничен так же (1 MiB на поток, затем `profile.max_output_bytes`), stdin закрыт, дерево процессов убивается при таймауте/отмене. Env — тот же вычищенный allow-list `shell_env`; пользовательское окружение не принимается.

**ОС:** кроссплатформенно. `powershell` → `pwsh`, затем `powershell` (оба работают на Windows; `pwsh` также на Unix), `python` → `python`, `python3`, `py`, `node` → `node`. Windows-специфика: снятие `\\?\`-префикса у путей (иначе PowerShell возвращает `SecurityError`), политика исполнения здесь не переопределяется — в отличие от `shell`, флага `-ExecutionPolicy Bypass` нет.

## 5. Git: базовые операции

Все девять инструментов живут в одном модуле `crates/tool-runtime/src/tools/git.rs`, регистрируются в `ToolRegistry::bootstrap` (`crates/tool-runtime/src/registry.rs`), а их JSON-схемы объявлены в `builtin_input_schema` (`crates/tool-runtime/src/manifest.rs`). Общие свойства:

- Процесс всегда запускается как `git -C <ctx.workspace_root> ...` — рабочая директория жёстко привязана к корню workspace (`ToolContext::workspace_root`), а не к переданному агентом пути.
- Аргументы передаются массивом `&[&str]` в `tokio::process::Command`; shell не используется, поэтому инъекции через `;`, `|`, backticks и подстановки невозможны. Опасные значения отсекаются отдельными валидаторами.
- Вывод ограничен `MAX_GIT_OUTPUT_BYTES = 256 * 1024` на каждый поток (`stdout`/`stderr`), обрезка отражается флагом `stdout_truncated`/`stderr_truncated`.
- Таймаут задаётся в `ToolDefinition.timeout` и применяется в `ToolRegistry::execute` через `tokio::time::timeout`; по истечении возвращается `ToolError::TimedOut`. Дочерний процесс не остаётся жить: у команды выставлен `kill_on_drop(true)` и `ProcessGuard::attach_process_tree`.
- `#[cfg(test)]`-модуль с тестами в файле начинается на строке 826 и в документацию не включён.

#### `git_status`

**Файл:** `crates/tool-runtime/src/tools/git.rs` (константы 10–17, исполнение 140–144)

**Что делает:** читает краткий статус репозитория workspace: текущую ветку и список изменённых файлов (`git status --short --branch`). Аргументов не принимает.

**Регистрация (константы и запись в registry):**
`crates/tool-runtime/src/tools/git.rs`, строки 10–17:
```rust
/// Stable registry identifier for repository status reads.
pub const STATUS_NAME: &str = "git_status";
/// User-facing description of the repository status tool.
pub const STATUS_DESCRIPTION: &str = "Show repository status";
/// Permission required to inspect repository status.
pub const STATUS_PERMISSIONS: &[Permission] = &[Permission::GitRead];
/// Maximum runtime for a repository status read.
pub const STATUS_TIMEOUT: Duration = Duration::from_secs(10);
```
`crates/tool-runtime/src/registry.rs`, строки 506–511:
```rust
        registry.register(ToolDefinition {
            name: tools::git::STATUS_NAME,
            description: tools::git::STATUS_DESCRIPTION,
            permissions: tools::git::STATUS_PERMISSIONS,
            timeout: tools::git::STATUS_TIMEOUT,
        });
```
Диспетчеризация по имени — `crates/tool-runtime/src/registry.rs`, строка 1327:
```rust
            tools::git::STATUS_NAME => tools::git::status(ctx, input).await,
```

**Схема аргументов:**
`crates/tool-runtime/src/manifest.rs`, строка 389 (общая ветка с `git_list_changed_files`):
```rust
        "git_status" | "git_list_changed_files" => object(serde_json::json!({}), &[]),
```
Serde-разбора нет: вход проверяется отдельным хелпером, `crates/tool-runtime/src/tools/git.rs`, строки 806–824:
```rust
fn ensure_no_input(input: Value) -> Result<(), ToolError> {
    ensure_no_input_for(input, STATUS_NAME)
}

fn ensure_no_input_for(input: Value, tool: &str) -> Result<(), ToolError> {
    if input.is_null()
        || input
            .as_object()
            .map(|object| object.is_empty())
            .unwrap_or(false)
    {
        Ok(())
    } else {
        Err(ToolError::InvalidInput {
            tool: tool.to_string(),
            message: "this tool does not accept input".to_string(),
        })
    }
}
```

**Валидация аргументов:**
`crates/tool-runtime/src/tools/git.rs`, строки 140–144:
```rust
/// Returns short branch and working-tree status for the workspace repository.
pub async fn status(ctx: &ToolContext, input: Value) -> Result<ToolResult, ToolError> {
    ensure_no_input(input)?;
    run_git(ctx, &["status", "--short", "--branch"]).await
}
```
Любой непустой объект аргументов (включая `{"path": ...}`) отклоняется с `ToolError::InvalidInput`.

**Исполнение:**
`crates/tool-runtime/src/tools/git.rs`, строки 668–722 (общий запуск для всех девяти инструментов):
```rust
async fn run_git(ctx: &ToolContext, args: &[&str]) -> Result<ToolResult, ToolError> {
    let mut command = Command::new("git");
    command.arg("-C").arg(&ctx.workspace_root);
    for arg in args {
        command.arg(arg);
    }
    command.stdout(Stdio::piped()).stderr(Stdio::piped());

    let output = run_bounded_git(&mut command)
        .await
        .map_err(|error| ToolError::Execution(format!("failed to run git: {error}")))?;

    let (stdout, stdout_truncated) = bounded_output(&output.stdout);
    let (stderr, stderr_truncated) = bounded_output(&output.stderr);
    let command_text = format!("git -C {} {}", ctx.workspace_root.display(), args.join(" "));

    if !output.status.success() {
        let message = if stderr.is_empty() {
            stdout.clone()
        } else {
            stderr.clone()
        };
        if message
            .to_ascii_lowercase()
            .contains("not a git repository")
        {
            return Err(ToolError::InvalidInput {
                tool: args.first().copied().unwrap_or("git").to_string(),
                message: format!(
                    "workspace '{}' is not a Git repository; select a repository workspace before using Git tools",
                    ctx.workspace_root.display()
                ),
            });
        }
        return Err(ToolError::Execution(format!(
            "{command_text} failed: {message}"
        )));
    }

    Ok(ToolResult {
        output: if stdout.is_empty() {
            format!("{command_text} completed successfully")
        } else {
            stdout.clone()
        },
        structured: json!({
            "command": command_text,
            "stdout": stdout,
            "stderr": stderr,
            "stdout_truncated": stdout_truncated,
            "stderr_truncated": stderr_truncated,
            "status_code": output.status.code(),
        }),
    })
}
```
`crates/tool-runtime/src/tools/git.rs`, строки 730–758 (`run_bounded_git`, используется и другими git-модулями):
```rust
pub(crate) async fn run_bounded_git(command: &mut Command) -> std::io::Result<BoundedGitOutput> {
    command
        .kill_on_drop(true)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = command.spawn()?;
    let _process_guard =
        crate::execution_policy_profiles::ProcessGuard::attach_process_tree(&mut child)?;
    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| std::io::Error::other("git stdout unavailable"))?;
    let stderr = child
        .stderr
        .take()
        .ok_or_else(|| std::io::Error::other("git stderr unavailable"))?;
    let mut stdout_reader = tokio::io::BufReader::new(stdout);
    let mut stderr_reader = tokio::io::BufReader::new(stderr);
    let stdout = read_bounded_git(&mut stdout_reader);
    let stderr = read_bounded_git(&mut stderr_reader);
    let status = child.wait();
    let (stdout, stderr, status) = tokio::join!(stdout, stderr, status);
    Ok(BoundedGitOutput {
        status: status?,
        stdout: stdout?,
        stderr: stderr?,
    })
}
```
`crates/tool-runtime/src/tools/git.rs`, строки 760–785 (чтение с ограничением и подготовка строк):
```rust
async fn read_bounded_git<R: tokio::io::AsyncRead + Unpin>(
    reader: &mut R,
) -> std::io::Result<Vec<u8>> {
    let mut output = Vec::with_capacity(MAX_GIT_OUTPUT_BYTES.min(16 * 1024));
    let mut chunk = [0_u8; 16 * 1024];
    loop {
        let read = reader.read(&mut chunk).await?;
        if read == 0 {
            break;
        }
        if output.len() <= MAX_GIT_OUTPUT_BYTES {
            output.extend_from_slice(&chunk[..read.min(MAX_GIT_OUTPUT_BYTES + 1 - output.len())]);
        }
    }
    Ok(output)
}

fn bounded_output(bytes: &[u8]) -> (String, bool) {
    let truncated = bytes.len() > MAX_GIT_OUTPUT_BYTES;
    let end = bytes.len().min(MAX_GIT_OUTPUT_BYTES);
    let mut output = String::from_utf8_lossy(&bytes[..end]).trim().to_string();
    if truncated {
        output.push_str("\n… output truncated");
    }
    (output, truncated)
}
```

**Ошибки и таймауты:** `STATUS_TIMEOUT` = 10 с, срабатывает в реестре (`ToolError::TimedOut`). Ошибка запуска процесса → `ToolError::Execution("failed to run git: ...")`; ненулевой код → `Execution("<command> failed: <stderr|stdout>")`; специальный случай «not a git repository» превращается в `InvalidInput` с подсказкой выбрать репозиторный workspace. Непустой вход → `InvalidInput("this tool does not accept input")`.

**Sandbox / ограничения путей / whitelist:** пути не принимаются; `git -C` жёстко указывает на `ctx.workspace_root`. Отдельного allow-list подкоманд нет — набор аргументов фиксирован в коде, shell не задействован, поэтому инъекция аргументов исключена.

**ОС:** Windows/macOS/Linux (`git` ищется в `PATH`). На Windows `ProcessGuard` вешает процесс в Job Object, чтобы убить всё дерево; на остальных платформах guard — no-op, работает `kill_on_drop`.

#### `git_diff`

**Файл:** `crates/tool-runtime/src/tools/git.rs` (константы 19–27, вход 96–100, исполнение 146–162)

**Что делает:** показывает незакоммиченные изменения рабочего дерева/индекса, опционально ограниченные одним путём внутри workspace. Не принимает `reference`/`stat_only` — для конкретного коммита нужно `git_show`.

**Регистрация (константы и запись в registry):**
`crates/tool-runtime/src/tools/git.rs`, строки 19–27:
```rust
/// Stable registry identifier for repository diff reads.
pub const DIFF_NAME: &str = "git_diff";
/// User-facing description of the repository diff tool.
pub const DIFF_DESCRIPTION: &str =
    "Show uncommitted changes in the working tree or index. For a specific commit use git_show.";
/// Permission required to inspect repository diffs.
pub const DIFF_PERMISSIONS: &[Permission] = &[Permission::GitRead];
/// Maximum runtime for a repository diff read.
pub const DIFF_TIMEOUT: Duration = Duration::from_secs(10);
```
`crates/tool-runtime/src/registry.rs`, строки 512–517:
```rust
        registry.register(ToolDefinition {
            name: tools::git::DIFF_NAME,
            description: tools::git::DIFF_DESCRIPTION,
            permissions: tools::git::DIFF_PERMISSIONS,
            timeout: tools::git::DIFF_TIMEOUT,
        });
```
`crates/tool-runtime/src/registry.rs`, строка 1328:
```rust
            tools::git::DIFF_NAME => tools::git::diff(ctx, input).await,
```

**Схема аргументов:**
`crates/tool-runtime/src/manifest.rs`, строки 386–393:
```rust
        // Each Git tool declares its own closed schema. A shared superset used
        // to promise `reference`/`stat_only` on `git_diff`, so a model could
        // build a call the executor then rejected.
        "git_status" | "git_list_changed_files" => object(serde_json::json!({}), &[]),
        "git_diff" => object(
            serde_json::json!({"path":string("Optional workspace path to limit the diff")}),
            &[],
        ),
```
Serde-разбор: `crates/tool-runtime/src/tools/git.rs`, строки 96–100:
```rust
#[derive(Debug, Deserialize, Default)]
#[serde(deny_unknown_fields)]
struct DiffInput {
    path: Option<String>,
}
```
Вход проходит через `parse_optional_input` (`crates/tool-runtime/src/tools/git.rs`, строки 787–804): `null` и `{}` дают `Default`, остальное парсится с `deny_unknown_fields`:
```rust
fn parse_optional_input<T: for<'de> Deserialize<'de> + Default>(
    input: &Value,
    tool: &str,
) -> Result<T, ToolError> {
    if input.is_null()
        || input
            .as_object()
            .map(|object| object.is_empty())
            .unwrap_or(false)
    {
        Ok(T::default())
    } else {
        serde_json::from_value(input.clone()).map_err(|error| ToolError::InvalidInput {
            tool: tool.to_string(),
            message: error.to_string(),
        })
    }
}
```

**Валидация аргументов:**
`crates/tool-runtime/src/tools/git.rs`, строки 146–162:
```rust
/// Returns a bounded working-tree diff, optionally scoped to one path.
pub async fn diff(ctx: &ToolContext, input: Value) -> Result<ToolResult, ToolError> {
    let input = parse_optional_input::<DiffInput>(&input, DIFF_NAME)?;
    let mut args = vec!["diff", "--no-ext-diff", "--unified=3"];
    if let Some(path) = input.path.as_deref() {
        if std::path::Path::new(path).is_absolute() {
            return Err(ToolError::InvalidInput {
                tool: DIFF_NAME.to_string(),
                message: "path must be workspace-relative (within the current worktree)"
                    .to_string(),
            });
        }
        args.push("--");
        args.push(path);
    }
    run_git(ctx, &args).await
}
```
Проверяется только абсолютность пути; относительный путь уходит после `--`, поэтому не может быть принят за флаг. `..` на уровне Rust не отсекается — git сам не выйдет за пределы worktree, но путь не канонизируется через sandbox (в отличие от `git_log`/`git_blame`). Неизвестные поля (`reference`, `stat_only`) дают `InvalidInput` с текстом `unknown field`.

**Исполнение:** `git -C <workspace_root> diff --no-ext-diff --unified=3 [-- <path>]` через `run_git`/`run_bounded_git` (см. `git_status`), вывод ограничен 256 КиБ.

**Ошибки и таймауты:** `DIFF_TIMEOUT` = 10 с. Неизвестное поле или неверный тип → `InvalidInput` от serde; абсолютный путь → `InvalidInput("path must be workspace-relative (within the current worktree)")`; прочие ошибки git → `Execution`/`TimedOut` как у `run_git`.

**Sandbox / ограничения путей / whitelist:** cwd фиксирован `git -C ctx.workspace_root`; абсолютные пути отклоняются до запуска git; путь передаётся только после разделителя `--`. Allow-list подкоманд отсутствует, набор флагов жёстко зашит (`--no-ext-diff`, `--unified=3`), shell не используется.

**ОС:** Windows/macOS/Linux; на Windows Job Object + `kill_on_drop`.

#### `git_commit`

**Файл:** `crates/tool-runtime/src/tools/git.rs` (константы 29–39, вход 102–108, исполнение 202–250, хелперы 164–200, 259–365)

**Что делает:** создаёт коммит. Если переданы `paths` — валидирует их, делает `git add -- <paths>` и коммитит только эти пути (`commit --only`), не захватывая чужие изменения. Если `paths` нет — коммитит только уже проиндексированное; при пустом индексе и грязном worktree возвращает ошибку, при чистом дереве — «нечего коммитить». В сообщение автоматически добавляется трейлер `Co-authored-by: EvoHime <...>` (если его ещё нет).

**Регистрация (константы и запись в registry):**
`crates/tool-runtime/src/tools/git.rs`, строки 29–39:
```rust
/// Stable registry identifier for committing workspace changes.
pub const COMMIT_NAME: &str = "git_commit";
/// User-facing description of the commit tool.
pub const COMMIT_DESCRIPTION: &str = "Create a git commit";
/// Permission required to stage and commit repository changes.
pub const COMMIT_PERMISSIONS: &[Permission] = &[Permission::GitWrite];
/// Maximum runtime for a repository commit.
pub const COMMIT_TIMEOUT: Duration = Duration::from_secs(20);
/// Git co-author trailer attributing commits to the official EvoHime GitHub account.
pub const EVOHIME_CO_AUTHOR_TRAILER: &str =
    "Co-authored-by: EvoHime <361535004+EvoHime@users.noreply.github.com>";
```
`crates/tool-runtime/src/registry.rs`, строки 518–523:
```rust
        registry.register(ToolDefinition {
            name: tools::git::COMMIT_NAME,
            description: tools::git::COMMIT_DESCRIPTION,
            permissions: tools::git::COMMIT_PERMISSIONS,
            timeout: tools::git::COMMIT_TIMEOUT,
        });
```
`crates/tool-runtime/src/registry.rs`, строка 1329:
```rust
            tools::git::COMMIT_NAME => tools::git::commit(ctx, input).await,
```

**Схема аргументов:**
`crates/tool-runtime/src/manifest.rs`, строки 375–385:
```rust
        "git_commit" => object(
            serde_json::json!({
                "message": string("Commit message"),
                "paths": {
                    "type": "array",
                    "items": string("Workspace-relative file path to stage and commit"),
                    "description": "Explicit task-only workspace-relative paths to stage and commit. If omitted, commits only already staged changes."
                }
            }),
            &["message"],
        ),
```
Serde-разбор: `crates/tool-runtime/src/tools/git.rs`, строки 102–108:
```rust
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct CommitInput {
    message: String,
    #[serde(default)]
    paths: Option<Vec<String>>,
}
```
Разбор в начале `commit` (`crates/tool-runtime/src/tools/git.rs`, строки 204–209) через `serde_json::from_value` с маппингом ошибки в `InvalidInput`.

**Валидация аргументов:**
`crates/tool-runtime/src/tools/git.rs`, строки 301–365 (`validate_commit_paths`):
```rust
fn validate_commit_paths(ctx: &ToolContext, paths: &[String]) -> Result<Vec<String>, ToolError> {
    if paths.is_empty() {
        return Err(ToolError::InvalidInput {
            tool: COMMIT_NAME.to_string(),
            message: "paths must be a non-empty list of workspace-relative paths".to_string(),
        });
    }
    let sandbox = ctx.sandbox()?;
    let mut validated = Vec::with_capacity(paths.len());
    for raw in paths {
        let trimmed = raw.trim();
        if trimmed.is_empty()
            || trimmed.starts_with('-')
            || trimmed.starts_with(':')
            || trimmed.contains(['\0', '\r', '\n', '*', '?', '['])
        {
            return Err(ToolError::InvalidInput {
                tool: COMMIT_NAME.to_string(),
                message: format!(
                    "invalid commit path `{raw}`: must be a workspace-relative path without flags, pathspec magic, or wildcards"
                ),
            });
        }
        let candidate = std::path::Path::new(trimmed);
        if candidate.is_absolute() {
            return Err(ToolError::InvalidInput {
                tool: COMMIT_NAME.to_string(),
                message: format!("commit path `{raw}` must be workspace-relative"),
            });
        }
        let mut has_normal = false;
        for component in candidate.components() {
            match component {
                std::path::Component::Normal(_) => has_normal = true,
                std::path::Component::CurDir => {}
                std::path::Component::ParentDir
                | std::path::Component::RootDir
                | std::path::Component::Prefix(_) => {
                    return Err(ToolError::InvalidInput {
                        tool: COMMIT_NAME.to_string(),
                        message: format!(
                            "commit path `{raw}` must stay within the workspace without `..`"
                        ),
                    });
                }
            }
        }
        if !has_normal {
            return Err(ToolError::InvalidInput {
                tool: COMMIT_NAME.to_string(),
                message: format!(
                    "commit path `{raw}` must name a specific file or subdirectory, not `.`"
                ),
            });
        }
        let full = ctx.workspace_root.join(candidate);
        if std::fs::symlink_metadata(&full).is_ok() {
            sandbox.resolve_existing_for_tool(trimmed, COMMIT_NAME)?;
        } else {
            sandbox.resolve_for_write(trimmed)?;
        }
        validated.push(trimmed.to_string());
    }
    Ok(validated)
}
```
Дополнительно валидируется состояние индекса (`inspect_staged_state`, строки 266–299) и сообщение через `with_evohime_co_author` (строки 164–200): пустое сообщение превращается в один трейлер, дубликат трейлера не добавляется, при существующем блоке трейлеров добавляется отдельной строкой.

**Исполнение:**
`crates/tool-runtime/src/tools/git.rs`, строки 202–250:
```rust
/// Commits either the explicitly supplied workspace-relative `paths` or the
/// already staged index changes, never staging unrelated working-tree files.
pub async fn commit(ctx: &ToolContext, input: Value) -> Result<ToolResult, ToolError> {
    let input: CommitInput =
        serde_json::from_value(input).map_err(|error| ToolError::InvalidInput {
            tool: COMMIT_NAME.to_string(),
            message: error.to_string(),
        })?;

    let message = with_evohime_co_author(&input.message);
    let commit_result = if let Some(raw_paths) = input.paths.as_deref() {
        let paths = validate_commit_paths(ctx, raw_paths)?;
        let mut add_args = Vec::with_capacity(paths.len() + 2);
        add_args.push("add");
        add_args.push("--");
        add_args.extend(paths.iter().map(String::as_str));
        run_git(ctx, &add_args).await?;

        let mut commit_args = Vec::with_capacity(paths.len() + 5);
        commit_args.extend(["commit", "-m", message.as_str(), "--only", "--"]);
        commit_args.extend(paths.iter().map(String::as_str));
        run_git(ctx, &commit_args).await
    } else {
        match inspect_staged_state(ctx).await? {
            StagedState::CleanWorktree => {
                return Ok(nothing_to_commit_result());
            }
            StagedState::NoStagedButDirtyWorktree => {
                return Err(ToolError::InvalidInput {
                    tool: COMMIT_NAME.to_string(),
                    message: "no staged changes to commit; pass explicit `paths` for task files or stage them first".to_string(),
                });
            }
            StagedState::HasStaged => run_git(ctx, &["commit", "-m", &message]).await,
        }
    };

    match commit_result {
        Ok(result) => Ok(result),
        Err(ToolError::Execution(message))
            if message.contains("nothing to commit")
                || message.contains("nothing added to commit")
                || message.contains("no changes added to commit") =>
        {
            Ok(nothing_to_commit_result())
        }
        Err(error) => Err(error),
    }
}
```
`crates/tool-runtime/src/tools/git.rs`, строки 259–299 (результат «нечего коммитить» и проверка индекса):
```rust
fn nothing_to_commit_result() -> ToolResult {
    ToolResult {
        output: "Изменений для коммита нет; коммит не требовался".to_string(),
        structured: json!({"status": "nothing_to_commit", "ok": false}),
    }
}

async fn inspect_staged_state(ctx: &ToolContext) -> Result<StagedState, ToolError> {
    let mut command = Command::new("git");
    command.arg("-C").arg(&ctx.workspace_root).args([
        "status",
        "--porcelain=v1",
        "--untracked-files=normal",
    ]);
    let output = run_bounded_git(&mut command)
        .await
        .map_err(|error| ToolError::Execution(format!("failed to inspect git status: {error}")))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
        return Err(ToolError::Execution(format!(
            "git status --porcelain=v1 failed: {stderr}"
        )));
    }
    let stdout = String::from_utf8_lossy(&output.stdout);
    let mut has_any_entry = false;
    for line in stdout.lines() {
        if line.len() < 2 {
            continue;
        }
        has_any_entry = true;
        let index_code = line.as_bytes()[0];
        if index_code != b' ' && index_code != b'?' && index_code != b'!' {
            return Ok(StagedState::HasStaged);
        }
    }
    if has_any_entry {
        Ok(StagedState::NoStagedButDirtyWorktree)
    } else {
        Ok(StagedState::CleanWorktree)
    }
}
```
Фактические команды: `git -C <root> add -- <paths>` и `git -C <root> commit -m <msg> --only -- <paths>`, либо `git -C <root> commit -m <msg>` для уже проиндексированного.

**Ошибки и таймауты:** `COMMIT_TIMEOUT` = 20 с (хватает на два последовательных вызова git). `InvalidInput` при пустом списке путей, флагах/`..`/wildcards/абсолютных путях, при грязном worktree без staged-изменений. Сообщения git «nothing to commit», «nothing added to commit», «no changes added to commit» конвертируются в успешный `ToolResult` с `{"status":"nothing_to_commit","ok":false}`. Остальные ошибки git → `Execution`; превышение времени → `TimedOut`.

**Sandbox / ограничения путей / whitelist:** пути обязаны быть workspace-relative без `..`, без префикса `-`/`:`, без `*`, `?`, `[`, `\0`, `\r`, `\n`; существующие пути проверяются `WorkspaceSandbox::resolve_existing_for_tool` (canonicalize + `starts_with(root)`), новые/удалённые — `resolve_for_write` (проверка канонического родителя). Команда запускается с `git -C ctx.workspace_root`; shell не используется; опасные флаги (`--force`, `--no-verify`) не предусмотрены. `GitWrite` требует approval по политике (`ApprovalMode::OnPermission`), превью для подтверждения — `git_commit` в `registry.rs` (строки 1996–2021).

**ОС:** Windows/macOS/Linux; на Windows Job Object + `kill_on_drop`.

#### `git_pull`

**Файл:** `crates/tool-runtime/src/tools/git.rs` (константы 41–48, вход 110–116, исполнение 367–379, валидация remote 558–666)

**Что делает:** тянет изменения из настроенного remote только fast-forward-режимом (`--ff-only`), с опциональными `remote` и `branch`.

**Регистрация (константы и запись в registry):**
`crates/tool-runtime/src/tools/git.rs`, строки 41–48:
```rust
/// Stable registry identifier for fast-forward-only pulls.
pub const PULL_NAME: &str = "git_pull";
/// User-facing description of the pull tool.
pub const PULL_DESCRIPTION: &str = "Pull updates from the configured remote";
/// Permission required to update the local repository from a remote.
pub const PULL_PERMISSIONS: &[Permission] = &[Permission::GitWrite];
/// Maximum runtime for a repository pull.
pub const PULL_TIMEOUT: Duration = Duration::from_secs(30);
```
`crates/tool-runtime/src/registry.rs`, строки 524–529:
```rust
        registry.register(ToolDefinition {
            name: tools::git::PULL_NAME,
            description: tools::git::PULL_DESCRIPTION,
            permissions: tools::git::PULL_PERMISSIONS,
            timeout: tools::git::PULL_TIMEOUT,
        });
```
`crates/tool-runtime/src/registry.rs`, строка 1330:
```rust
            tools::git::PULL_NAME => tools::git::pull(ctx, input).await,
```

**Схема аргументов:**
`crates/tool-runtime/src/manifest.rs`, строки 406–409:
```rust
        "git_pull" => object(
            serde_json::json!({"remote":string("Optional configured remote"),"branch":string("Optional branch")}),
            &[],
        ),
```
Serde-разбор: `crates/tool-runtime/src/tools/git.rs`, строки 110–116 (общая структура для pull/push):
```rust
#[derive(Debug, Deserialize, Default)]
struct RemoteInput {
    remote: Option<String>,
    branch: Option<String>,
    #[serde(default)]
    force: bool,
}
```
`RemoteInput` не имеет `deny_unknown_fields`; разбор идёт через `parse_optional_input` (строки 787–804), поэтому `{}` и `null` допустимы. Поле `force` схемой pull не декларируется и в `pull` не используется.

**Валидация аргументов:**
`crates/tool-runtime/src/tools/git.rs`, строки 367–379:
```rust
/// Pulls from the configured remote using fast-forward-only semantics.
pub async fn pull(ctx: &ToolContext, input: Value) -> Result<ToolResult, ToolError> {
    let input = parse_optional_input::<RemoteInput>(&input, PULL_NAME)?;
    validate_configured_remote(ctx, input.remote.as_deref().unwrap_or("origin")).await?;
    let mut args = vec!["pull", "--ff-only"];
    if let Some(remote) = input.remote.as_deref() {
        args.push(remote);
    }
    if let Some(branch) = input.branch.as_deref() {
        args.push(branch);
    }
    run_git(ctx, &args).await
}
```
`crates/tool-runtime/src/tools/git.rs`, строки 558–579 (`validate_configured_remote`):
```rust
async fn validate_configured_remote(ctx: &ToolContext, remote: &str) -> Result<(), ToolError> {
    if remote.is_empty() || remote.starts_with('-') || remote.contains(['/', '\\']) {
        return Err(ToolError::Execution("git remote name is not safe".into()));
    }
    let mut command = Command::new("git");
    command
        .arg("-C")
        .arg(&ctx.workspace_root)
        .args(["remote", "get-url", remote]);
    let output = run_bounded_git(&mut command)
        .await
        .map_err(|error| ToolError::Execution(format!("failed to inspect git remote: {error}")))?;
    if !output.status.success() {
        return Err(ToolError::Execution("git remote URL is unavailable".into()));
    }
    let raw = String::from_utf8_lossy(&output.stdout).trim().to_owned();
    #[cfg(test)]
    if std::path::Path::new(&raw).is_absolute() {
        return Ok(());
    }
    validate_remote_url(&raw)
}
```
`crates/tool-runtime/src/tools/git.rs`, строки 581–666 (`validate_remote_url`: схемы `https`/`ssh`/`git`, запрет портов, userinfo, query/fragment, `..`, `%2e`/`%2f`/`%5c`, локальных/UNC-путей; host по умолчанию `github.com,gitlab.com,bitbucket.org` или `EVOHIME_GIT_ALLOWED_REMOTE_HOSTS`):
```rust
fn validate_remote_url(raw: &str) -> Result<(), ToolError> {
    let raw_lower = raw.to_ascii_lowercase();
    if raw_lower.contains("/../")
        || raw_lower.contains("\\..\\")
        || raw_lower.contains("%2e")
        || raw_lower.contains("%2f")
        || raw_lower.contains("%5c")
    {
        return Err(ToolError::Execution(
            "git remote repository path is not canonical".into(),
        ));
    }
    let (host, path) = if raw.contains("://") {
        if let Some((_, authority_and_path)) = raw.split_once("://") {
            let authority = authority_and_path
                .split(['/', '?', '#'])
                .next()
                .unwrap_or_default();
            if authority.contains(':') {
                return Err(ToolError::Execution(
                    "git remote URL scheme is not allowed".into(),
                ));
            }
        }
        let url = Url::parse(raw)
            .map_err(|_| ToolError::Execution("git remote URL is invalid".into()))?;
        if !matches!(url.scheme(), "https" | "ssh" | "git")
            || url.query().is_some()
            || url.fragment().is_some()
            || url.port().is_some()
        {
            return Err(ToolError::Execution(
                "git remote URL scheme is not allowed".into(),
            ));
        }
        if !url.username().is_empty() || url.password().is_some() {
            return Err(ToolError::Execution(
                "credential-bearing git remote is not allowed".into(),
            ));
        }
        (
            url.host_str().unwrap_or_default().to_ascii_lowercase(),
            url.path().to_owned(),
        )
    } else {
        let (user_host, path) = raw.split_once(':').ok_or_else(|| {
            ToolError::Execution("local or UNC git remotes are not allowed".into())
        })?;
        let (user, host) = user_host
            .split_once('@')
            .ok_or_else(|| ToolError::Execution("SSH git remote must use git@host:path".into()))?;
        if user != "git" {
            return Err(ToolError::Execution(
                "SSH git remote user must be git".into(),
            ));
        }
        (host.to_ascii_lowercase(), path.to_owned())
    };
    let allowed = std::env::var("EVOHIME_GIT_ALLOWED_REMOTE_HOSTS")
        .unwrap_or_else(|_| "github.com,gitlab.com,bitbucket.org".into());
    if !allowed
        .split(',')
        .map(|value| value.trim().to_ascii_lowercase())
        .any(|value| value == host)
    {
        return Err(ToolError::Execution(
            "git remote host is not allowlisted".into(),
        ));
    }
    let path = path.trim_matches('/');
    let encoded_lower = path.to_ascii_lowercase();
    if path.is_empty()
        || path.contains("..")
        || path.contains("//")
        || path.contains('\\')
        || encoded_lower.contains("%2e")
        || encoded_lower.contains("%2f")
        || encoded_lower.contains("%5c")
        || encoded_lower.contains('%')
    {
        return Err(ToolError::Execution(
            "git remote repository path is not canonical".into(),
        ));
    }
    Ok(())
}
```
Ветка `branch` не проходит отдельную проверку на префикс `-` — она добавляется позиционным аргументом, поэтому злоупотребление возможно только как флаг git (например `--all`), инъекции команд нет.

**Исполнение:** `git -C <workspace_root> pull --ff-only [remote] [branch]` через `run_git` (см. `git_status`); ограничение вывода 256 КиБ на поток.

**Ошибки и таймауты:** `PULL_TIMEOUT` = 30 с. `Execution("git remote name is not safe")` для пустого/с `/`, `\`, `-`; `Execution("git remote URL is unavailable")`, если `git remote get-url` не сработал; ошибки политики URL (схема/хост/креды/неканонический путь); конфликт non-fast-forward → `Execution` с сообщением git; превышение времени → `TimedOut`.

**Sandbox / ограничения путей / whitelist:** cwd — `ctx.workspace_root`; remote проверяется и по имени, и по фактическому URL из конфигурации; host allow-list (`EVOHIME_GIT_ALLOWED_REMOTE_HOSTS`), схемы только `https`/`ssh`/`git`; shell не используется, флаги фиксированы (`--ff-only`).

**ОС:** Windows/macOS/Linux; на Windows Job Object + `kill_on_drop`.

#### `git_push`

**Файл:** `crates/tool-runtime/src/tools/git.rs` (константы 50–57, вход 110–116, исполнение 381–397, политика 512–556)

**Что делает:** публикует одну обычную локальную ветку либо точный HEAD проверенного отдельного worktree в существующую разрешённую ветку `HEAD:refs/heads/BRANCH`. Для worktree проверяются точный SHA удалённой ветки и возможность fast-forward до отправки, затем точные локальный и удалённый SHA после неё. Произвольные refspec, принудительная отправка и удаление веток запрещены. При конфликте требуется заново сверить состояние, а не повторять тот же вызов.

**Регистрация (константы и запись в registry):**
`crates/tool-runtime/src/tools/git.rs`, строки 50–57:
```rust
/// Stable registry identifier for publishing commits to a remote.
pub const PUSH_NAME: &str = "git_push";
/// User-facing description of the push tool.
pub const PUSH_DESCRIPTION: &str = "Push commits to the configured remote";
/// Permission required to publish repository changes.
pub const PUSH_PERMISSIONS: &[Permission] = &[Permission::GitWrite];
/// Maximum runtime for a repository push.
pub const PUSH_TIMEOUT: Duration = Duration::from_secs(30);
```
`crates/tool-runtime/src/registry.rs`, строки 530–535:
```rust
        registry.register(ToolDefinition {
            name: tools::git::PUSH_NAME,
            description: tools::git::PUSH_DESCRIPTION,
            permissions: tools::git::PUSH_PERMISSIONS,
            timeout: tools::git::PUSH_TIMEOUT,
        });
```
`crates/tool-runtime/src/registry.rs`, строка 1331:
```rust
            tools::git::PUSH_NAME => tools::git::push(ctx, input).await,
```

**Схема аргументов:**
`crates/tool-runtime/src/manifest.rs`, строки 410–413:
```rust
        "git_push" => object(
            serde_json::json!({"remote":string("Optional configured remote"),"branch":string("Optional branch"),"force":{"type":"boolean"}}),
            &[],
        ),
```
Serde-разбор — та же `RemoteInput` (`crates/tool-runtime/src/tools/git.rs`, строки 110–116) через `parse_optional_input`; поле `force` присутствует и именно оно блокируется политикой.

**Валидация аргументов:**
`crates/tool-runtime/src/tools/git.rs`, строки 381–397:
```rust
/// Publishes local commits to the configured remote.
pub async fn push(ctx: &ToolContext, input: Value) -> Result<ToolResult, ToolError> {
    let input = parse_optional_input::<RemoteInput>(&input, PUSH_NAME)?;

    // Validate network policy (7.12)
    validate_push_policy(&input)?;
    validate_configured_remote(ctx, input.remote.as_deref().unwrap_or("origin")).await?;

    let mut args = vec!["push"];
    if let Some(remote) = input.remote.as_deref() {
        args.push(remote);
    }
    if let Some(branch) = input.branch.as_deref() {
        args.push(branch);
    }
    run_git(ctx, &args).await
}
```
`crates/tool-runtime/src/tools/git.rs`, строки 512–556 (`validate_push_policy`):
```rust
/// Validate git push network policy: block force push and enforce remote/branch restrictions (7.12)
fn validate_push_policy(input: &RemoteInput) -> Result<(), ToolError> {
    // Reject explicit force flag
    if input.force {
        return Err(ToolError::Execution(
            "force push (--force, --force-with-lease) is not allowed; use normal push".to_string(),
        ));
    }

    // Check for force-like patterns in branch/remote strings (defense-in-depth)
    for value in [input.remote.as_deref(), input.branch.as_deref()]
        .iter()
        .flatten()
    {
        let lower = value.to_lowercase();
        if lower.contains("--force")
            || lower.contains("--force-with-lease")
            || lower.contains("--no-verify")
        {
            return Err(ToolError::Execution(
                "unsafe git operations are not allowed".to_string(),
            ));
        }
    }

    // Validate remote against allowlist (optional, from env EVOHIME_GIT_ALLOWED_REMOTES)
    if let Ok(allowlist_str) = std::env::var("EVOHIME_GIT_ALLOWED_REMOTES") {
        if let Some(remote) = input.remote.as_deref() {
            let remote_trimmed = remote.trim();
            if !remote_trimmed.is_empty() {
                let allowed_remotes: Vec<&str> =
                    allowlist_str.split(',').map(|s| s.trim()).collect();
                if !allowed_remotes.contains(&remote_trimmed) {
                    return Err(ToolError::Execution(format!(
                        "push to remote '{}' is not allowed (allowlist: {})",
                        remote_trimmed,
                        allowed_remotes.join(", ")
                    )));
                }
            }
        }
    }

    Ok(())
}
```
Дополнительно вызывается `validate_configured_remote` (строки 558–579) и `validate_remote_url` (строки 581–666, см. `git_pull`).

**Исполнение:** `git -C <workspace_root> push [remote] [branch]` через `run_git`; вывод ограничен 256 КиБ на поток.

**Ошибки и таймауты:** `PUSH_TIMEOUT` = 30 с. `force: true` → `Execution("force push (--force, --force-with-lease) is not allowed; use normal push")`; force-подобные подстроки в `remote`/`branch` → `Execution("unsafe git operations are not allowed")`; не входящий в `EVOHIME_GIT_ALLOWED_REMOTES` remote → `Execution("push to remote '...' is not allowed ...")`; небезопасное имя remote и проблемы URL — как у `git_pull`; отказ сервера/нехватка прав → `Execution` с текстом git; превышение времени → `TimedOut`.

**Sandbox / ограничения путей / whitelist:** cwd — `ctx.workspace_root`; двойная сеть ограничений: allow-list имён remote (`EVOHIME_GIT_ALLOWED_REMOTES`), allow-list хостов URL (`EVOHIME_GIT_ALLOWED_REMOTE_HOSTS`), разрешённые схемы `https`/`ssh`/`git`, запрет userinfo/портов/query/fragment и неканонических путей. Force-флаги не передаются вовсе; фильтр строк — defense-in-depth. Замечание: `branch`, начинающаяся с `-` (например `--all`), отдельно не отклоняется, но shell-инъекция невозможна.

**ОС:** Windows/macOS/Linux; на Windows Job Object + `kill_on_drop`.

#### `git_log`

**Файл:** `crates/tool-runtime/src/tools/git.rs` (константы 59–66, вход 118–123, исполнение 399–425, пути 506–510)

**Что делает:** отдаёт ограниченную историю репозитория или одного файла/каталога: `max_count` от 1 до 100 (по умолчанию 20), формат `fuller`, даты `iso-strict`.

**Регистрация (константы и запись в registry):**
`crates/tool-runtime/src/tools/git.rs`, строки 59–66:
```rust
/// Stable registry identifier for repository history reads.
pub const LOG_NAME: &str = "git_log";
/// User-facing description of the repository history tool.
pub const LOG_DESCRIPTION: &str = "Show bounded repository history";
/// Permission required to inspect repository history.
pub const LOG_PERMISSIONS: &[Permission] = &[Permission::GitRead];
/// Maximum runtime for a repository history read.
pub const LOG_TIMEOUT: Duration = Duration::from_secs(10);
```
`crates/tool-runtime/src/registry.rs`, строки 536–541:
```rust
        registry.register(ToolDefinition {
            name: tools::git::LOG_NAME,
            description: tools::git::LOG_DESCRIPTION,
            permissions: tools::git::LOG_PERMISSIONS,
            timeout: tools::git::LOG_TIMEOUT,
        });
```
`crates/tool-runtime/src/registry.rs`, строка 1332:
```rust
            tools::git::LOG_NAME => tools::git::log(ctx, input).await,
```

**Схема аргументов:**
`crates/tool-runtime/src/manifest.rs`, строки 394–397:
```rust
        "git_log" => object(
            serde_json::json!({"max_count":integer(),"path":string("Optional workspace path")}),
            &[],
        ),
```
`integer()` в `manifest.rs` — `{"type":"integer","minimum":1}` (строка 72). Serde-разбор: `crates/tool-runtime/src/tools/git.rs`, строки 118–123:
```rust
#[derive(Debug, Deserialize)]
struct LogInput {
    #[serde(default = "default_log_count")]
    max_count: u16,
    path: Option<String>,
}
```
`default_log_count` (строки 483–485) возвращает `20`; `LogInput` без `deny_unknown_fields`.

**Валидация аргументов:**
`crates/tool-runtime/src/tools/git.rs`, строки 399–425:
```rust
/// Returns a bounded history for the current repository or an optional path.
pub async fn log(ctx: &ToolContext, input: Value) -> Result<ToolResult, ToolError> {
    let input: LogInput =
        serde_json::from_value(input).map_err(|error| ToolError::InvalidInput {
            tool: LOG_NAME.to_string(),
            message: error.to_string(),
        })?;
    if !(1..=100).contains(&input.max_count) {
        return Err(ToolError::InvalidInput {
            tool: LOG_NAME.to_string(),
            message: "max_count must be between 1 and 100".into(),
        });
    }
    let count = format!("-{}", input.max_count);
    let mut args = vec![
        "log",
        "--no-ext-diff",
        "--date=iso-strict",
        "--format=fuller",
        count.as_str(),
    ];
    if let Some(path) = input.path.as_deref() {
        validate_git_path(ctx, path, LOG_NAME)?;
        args.extend(["--", path]);
    }
    run_git(ctx, &args).await
}
```
`crates/tool-runtime/src/tools/git.rs`, строки 506–510:
```rust
fn validate_git_path(ctx: &ToolContext, path: &str, tool: &str) -> Result<(), ToolError> {
    ctx.sandbox()?
        .resolve_existing_for_tool(path, tool)
        .map(|_| ())
}
```
То есть путь должен существовать и после канонизации лежать внутри workspace, иначе `ToolError::NotFound` или `ToolError::WorkspaceBoundaryDenied(FilesystemRead)`.

**Исполнение:** `git -C <workspace_root> log --no-ext-diff --date=iso-strict --format=fuller -<N> [-- <path>]` через `run_git`; вывод ограничен 256 КиБ.

**Ошибки и таймауты:** `LOG_TIMEOUT` = 10 с. `max_count` вне 1..=100 → `InvalidInput`; неверный тип/поле → `InvalidInput` от serde; несуществующий путь → `NotFound`; вне workspace → `WorkspaceBoundaryDenied`; ошибки git → `Execution`; timeout → `TimedOut`.

**Sandbox / ограничения путей / whitelist:** cwd — `ctx.workspace_root`; путь канонизируется через `WorkspaceSandbox` и обязан остаться внутри корня; передаётся после `--`. `max_count` форматируется как `-<число>` и не может стать произвольным флагом. Shell не используется.

**ОС:** Windows/macOS/Linux; на Windows Job Object + `kill_on_drop`.

#### `git_show`

**Файл:** `crates/tool-runtime/src/tools/git.rs` (константы 68–75, вход 125–131, исполнение 427–441, ревизия 491–504)

**Что делает:** показывает ограниченный diff коммита/объекта по ревизии (по умолчанию `HEAD`), опционально только статистику (`--stat`).

**Регистрация (константы и запись в registry):**
`crates/tool-runtime/src/tools/git.rs`, строки 68–75:
```rust
/// Stable registry identifier for showing a commit or object.
pub const SHOW_NAME: &str = "git_show";
/// User-facing description of the object display tool.
pub const SHOW_DESCRIPTION: &str = "Show a bounded commit or object diff";
/// Permission required to inspect repository objects.
pub const SHOW_PERMISSIONS: &[Permission] = &[Permission::GitRead];
/// Maximum runtime for a repository object read.
pub const SHOW_TIMEOUT: Duration = Duration::from_secs(10);
```
`crates/tool-runtime/src/registry.rs`, строки 542–547:
```rust
        registry.register(ToolDefinition {
            name: tools::git::SHOW_NAME,
            description: tools::git::SHOW_DESCRIPTION,
            permissions: tools::git::SHOW_PERMISSIONS,
            timeout: tools::git::SHOW_TIMEOUT,
        });
```
`crates/tool-runtime/src/registry.rs`, строка 1333:
```rust
            tools::git::SHOW_NAME => tools::git::show(ctx, input).await,
```

**Схема аргументов:**
`crates/tool-runtime/src/manifest.rs`, строки 398–401:
```rust
        "git_show" => object(
            serde_json::json!({"reference":string("Optional revision, defaults to HEAD"),"stat_only":{"type":"boolean"}}),
            &[],
        ),
```
`crates/tool-runtime/src/tools/git.rs`, строки 125–131:
```rust
#[derive(Debug, Deserialize)]
struct ShowInput {
    #[serde(default = "default_ref")]
    reference: String,
    #[serde(default)]
    stat_only: bool,
}
```
`default_ref` (строки 487–489) возвращает `"HEAD"`.

**Валидация аргументов:**
`crates/tool-runtime/src/tools/git.rs`, строки 427–441:
```rust
/// Shows a bounded commit or object diff selected by the input reference.
pub async fn show(ctx: &ToolContext, input: Value) -> Result<ToolResult, ToolError> {
    let input: ShowInput =
        serde_json::from_value(input).map_err(|error| ToolError::InvalidInput {
            tool: SHOW_NAME.to_string(),
            message: error.to_string(),
        })?;
    validate_revision(&input.reference, SHOW_NAME)?;
    let mut args = vec!["show", "--no-ext-diff", "--format=fuller"];
    if input.stat_only {
        args.push("--stat");
    }
    args.push(&input.reference);
    run_git(ctx, &args).await
}
```
`crates/tool-runtime/src/tools/git.rs`, строки 491–504:
```rust
fn validate_revision(reference: &str, tool: &str) -> Result<(), ToolError> {
    let value = reference.trim();
    if value.is_empty()
        || value.starts_with('-')
        || value.contains(['\n', '\r', '\0'])
        || value.len() > 256
    {
        return Err(ToolError::InvalidInput {
            tool: tool.into(),
            message: "reference is empty or unsafe".into(),
        });
    }
    Ok(())
}
```

**Исполнение:** `git -C <workspace_root> show --no-ext-diff --format=fuller [--stat] <reference>` через `run_git`; вывод ограничен 256 КиБ (при большом коммите ставится маркер обрезки).

**Ошибки и таймауты:** `SHOW_TIMEOUT` = 10 с. Пустая/слишком длинная ревизия, ревизия с `-` в начале или переводами строк → `InvalidInput("reference is empty or unsafe")`; несуществующая ревизия → `Execution` с текстом git; timeout → `TimedOut`.

**Sandbox / ограничения путей / whitelist:** путь не принимается; cwd фиксирован `git -C ctx.workspace_root`; ревизия не может начинаться с `-` (не станет флагом), длина ≤ 256, без управляющих символов. Shell не используется, набор флагов жёстко зашит.

**ОС:** Windows/macOS/Linux; на Windows Job Object + `kill_on_drop`.

#### `git_blame`

**Файл:** `crates/tool-runtime/src/tools/git.rs` (константы 77–84, вход 133–138, исполнение 443–475)

**Что делает:** показывает авторство строк для файла workspace, опционально для диапазона до 500 строк; путь обязателен.

**Регистрация (константы и запись в registry):**
`crates/tool-runtime/src/tools/git.rs`, строки 77–84:
```rust
/// Stable registry identifier for line ownership reads.
pub const BLAME_NAME: &str = "git_blame";
/// User-facing description of the line ownership tool.
pub const BLAME_DESCRIPTION: &str = "Show line ownership for a workspace file range";
/// Permission required to inspect repository line history.
pub const BLAME_PERMISSIONS: &[Permission] = &[Permission::GitRead];
/// Maximum runtime for a line ownership read.
pub const BLAME_TIMEOUT: Duration = Duration::from_secs(10);
```
`crates/tool-runtime/src/registry.rs`, строки 548–553:
```rust
        registry.register(ToolDefinition {
            name: tools::git::BLAME_NAME,
            description: tools::git::BLAME_DESCRIPTION,
            permissions: tools::git::BLAME_PERMISSIONS,
            timeout: tools::git::BLAME_TIMEOUT,
        });
```
`crates/tool-runtime/src/registry.rs`, строка 1334:
```rust
            tools::git::BLAME_NAME => tools::git::blame(ctx, input).await,
```

**Схема аргументов:**
`crates/tool-runtime/src/manifest.rs`, строки 402–405:
```rust
        "git_blame" => object(
            serde_json::json!({"path":string("Workspace-relative file path"),"start_line":integer(),"end_line":integer()}),
            &["path"],
        ),
```
`crates/tool-runtime/src/tools/git.rs`, строки 133–138:
```rust
#[derive(Debug, Deserialize)]
struct BlameInput {
    path: String,
    start_line: Option<u32>,
    end_line: Option<u32>,
}
```

**Валидация аргументов:**
`crates/tool-runtime/src/tools/git.rs`, строки 443–475:
```rust
/// Returns line ownership for a bounded workspace-relative file range.
pub async fn blame(ctx: &ToolContext, input: Value) -> Result<ToolResult, ToolError> {
    let input: BlameInput =
        serde_json::from_value(input).map_err(|error| ToolError::InvalidInput {
            tool: BLAME_NAME.to_string(),
            message: error.to_string(),
        })?;
    let path = input.path.trim();
    if path.is_empty() || path.starts_with('-') {
        return Err(ToolError::InvalidInput {
            tool: BLAME_NAME.into(),
            message: "path must be a non-empty workspace-relative path".into(),
        });
    }
    validate_git_path(ctx, path, BLAME_NAME)?;
    let range = match (input.start_line, input.end_line) {
        (Some(start), Some(end)) if start >= 1 && end >= start && end - start < 500 => {
            Some(format!("{start},{end}"))
        }
        (None, None) => None,
        _ => {
            return Err(ToolError::InvalidInput {
                tool: BLAME_NAME.into(),
                message: "line range must be 1..500 lines and end_line >= start_line".into(),
            })
        }
    };
    let mut args = vec!["blame", "--", path];
    if let Some(range) = range.as_deref() {
        args = vec!["blame", "-L", range, "--", path];
    }
    run_git(ctx, &args).await
}
```
Путь проверяется через `validate_git_path` (`crates/tool-runtime/src/tools/git.rs`, строки 506–510) — существование и нахождение внутри workspace.

**Исполнение:** `git -C <workspace_root> blame [ -L <start>,<end> ] -- <path>` через `run_git`; вывод ограничен 256 КиБ.

**Ошибки и таймауты:** `BLAME_TIMEOUT` = 10 с. Пустой путь или путь с `-` в начале → `InvalidInput`; диапазон задан частично, `start < 1`, `end < start` или `end - start >= 500` → `InvalidInput("line range must be 1..500 lines and end_line >= start_line")`; отсутствующий файл → `NotFound`; вне workspace → `WorkspaceBoundaryDenied`; ошибки git → `Execution`; timeout → `TimedOut`.

**Sandbox / ограничения путей / whitelist:** путь канонизируется `WorkspaceSandbox` и обязан остаться внутри корня; передаётся после `--`; диапазон формируется из `u32`-чисел, поэтому не может содержать флаги. cwd фиксирован, shell не используется.

**ОС:** Windows/macOS/Linux; на Windows Job Object + `kill_on_drop`.

#### `git_list_changed_files`

**Файл:** `crates/tool-runtime/src/tools/git.rs` (константы 86–94, исполнение 477–481)

**Что делает:** отдаёт только список изменённых файлов со статусами (`git status --short --untracked-files=all`), включая все untracked; для полной информации о ветке и ahead/behind нужен `git_status`.

**Регистрация (константы и запись в registry):**
`crates/tool-runtime/src/tools/git.rs`, строки 86–94:
```rust
/// Stable registry identifier for changed-file listings.
pub const CHANGED_FILES_NAME: &str = "git_list_changed_files";
/// User-facing description of the changed-file listing tool.
pub const CHANGED_FILES_DESCRIPTION: &str = "List changed files with status. Use when you only need file names + status; for full branch/ahead-behind info use git_status.";
/// Permission required to inspect changed-file status.
pub const CHANGED_FILES_PERMISSIONS: &[Permission] = &[Permission::GitRead];
/// Maximum runtime for a changed-file listing.
pub const CHANGED_FILES_TIMEOUT: Duration = Duration::from_secs(10);
const MAX_GIT_OUTPUT_BYTES: usize = 256 * 1024;
```
`crates/tool-runtime/src/registry.rs`, строки 554–559:
```rust
        registry.register(ToolDefinition {
            name: tools::git::CHANGED_FILES_NAME,
            description: tools::git::CHANGED_FILES_DESCRIPTION,
            permissions: tools::git::CHANGED_FILES_PERMISSIONS,
            timeout: tools::git::CHANGED_FILES_TIMEOUT,
        });
```
`crates/tool-runtime/src/registry.rs`, строка 1335:
```rust
            tools::git::CHANGED_FILES_NAME => tools::git::changed_files(ctx, input).await,
```

**Схема аргументов:**
`crates/tool-runtime/src/manifest.rs`, строка 389:
```rust
        "git_status" | "git_list_changed_files" => object(serde_json::json!({}), &[]),
```
Serde-разбора нет — вход проверяется `ensure_no_input_for(input, CHANGED_FILES_NAME)` (`crates/tool-runtime/src/tools/git.rs`, строки 810–824, приведён в `git_status`).

**Валидация аргументов:**
`crates/tool-runtime/src/tools/git.rs`, строки 477–481:
```rust
/// Lists changed workspace files with their repository status.
pub async fn changed_files(ctx: &ToolContext, input: Value) -> Result<ToolResult, ToolError> {
    ensure_no_input_for(input, CHANGED_FILES_NAME)?;
    run_git(ctx, &["status", "--short", "--untracked-files=all"]).await
}
```
Любой непустой объект аргументов отклоняется с `InvalidInput("this tool does not accept input")`.

**Исполнение:** `git -C <workspace_root> status --short --untracked-files=all` через `run_git`; вывод ограничен 256 КиБ (флаг `stdout_truncated`).

**Ошибки и таймауты:** `CHANGED_FILES_TIMEOUT` = 10 с. Непустой вход → `InvalidInput`; не-репозиторий → `InvalidInput` с подсказкой выбрать репозиторный workspace; прочие ошибки git → `Execution`; timeout → `TimedOut`.

**Sandbox / ограничения путей / whitelist:** пути не принимаются; cwd фиксирован `git -C ctx.workspace_root`; набор флагов зашит в код; shell не используется.

**ОС:** Windows/macOS/Linux; на Windows Job Object + `kill_on_drop`.

#### Общее: `run_bounded_git` и sandbox

**Файл:** `crates/tool-runtime/src/tools/git.rs` (730–758) и `crates/tool-runtime/src/sandbox.rs` (1–166)

**Что делает:** `run_bounded_git` — единая точка запуска git для базового и расширенного модулей: `stdin` закрыт, потоки читаются параллельно с ограничением, оба потока и `wait` опрашиваются через `tokio::join!`, процесс убивается при drop будущего (таймаут/отмена) и помещается в Job Object на Windows. `WorkspaceSandbox` — резолвер путей: `resolve_existing_for_tool` канонизирует существующий путь (с попыткой однозначного поиска по суффиксу) и требует `starts_with(root)`, `resolve_for_write` канонизирует ближайшего существующего предка и тоже требует нахождения внутри корня.

**Регистрация (константы и запись в registry):** нет — это внутренние помощники; `run_bounded_git` объявлен `pub(crate)` и используется модулями `tools::git` и `tools::git_advanced`.

**Схема аргументов:** нет; `WorkspaceSandbox::new` принимает корень workspace (`crates/tool-runtime/src/sandbox.rs`, строки 13–24):
```rust
    pub fn new(root: impl AsRef<Path>) -> Result<Self, ToolError> {
        let root = root
            .as_ref()
            .canonicalize()
            .map_err(|e| ToolError::Execution(format!("workspace root invalid: {e}")))?;
        if !root.is_dir() {
            return Err(ToolError::Execution(
                "workspace root is not a directory".into(),
            ));
        }
        Ok(Self { root })
    }
```

**Валидация аргументов:** в sandbox — только границы workspace (`crates/tool-runtime/src/sandbox.rs`, строки 90–96):
```rust
    fn ensure_inside(&self, path: PathBuf, permission: Permission) -> Result<PathBuf, ToolError> {
        if path.starts_with(&self.root) {
            Ok(path)
        } else {
            Err(ToolError::WorkspaceBoundaryDenied(permission))
        }
    }
```

**Исполнение:** `run_bounded_git` и `read_bounded_git` приведены в разделе `git_status`; константа `MAX_GIT_OUTPUT_BYTES = 256 * 1024` — `crates/tool-runtime/src/tools/git.rs`, строка 94.

**Ошибки и таймауты:**
- `ToolError::Execution("failed to run git: <io>")` — git не найден/не запустился.
- `ToolError::Execution("<command> failed: <message>")` — ненулевой exit code.
- `ToolError::InvalidInput` — небезопасные/некорректные аргументы или workspace не является git-репозиторием.
- `ToolError::NotFound` — существующий путь не найден (с русской подсказкой и списком соседних записей).
- `ToolError::WorkspaceBoundaryDenied(permission)` — выход за корень workspace.
- `ToolError::TimedOut(definition.timeout)` — сработал внешний таймаут реестра (10/20/30 с по инструменту); дочерний процесс убивается.
- `ToolError::Execution("tool cancelled")` — отмена через `CancellationToken`.

**Sandbox / ограничения путей / whitelist:** все git-команды выполняются с `-C <ctx.workspace_root>`, поэтому рабочая директория не может быть изменена агентом; пользовательские пути проверяются либо на абсолютность/`..`/wildcards (diff, commit), либо канонизируются sandbox (log, blame). Allow-list подкоманд как такового нет — вместо него закрытый набор функций с фиксированными аргументами; дополнительно ограничены сетевые операции (схемы, хосты, имена remote, запрет force). Shell не используется, поэтому инъекция через `;`, `&&`, `$()` и обратные кавычки невозможна.

**ОС:** Windows — Job Object (`windows_sys`, `ProcessGuard::attach_process_tree`, `crates/tool-runtime/src/execution_policy_profiles.rs`, строки 426–445) плюс `kill_on_drop(true)`; macOS/Linux — `kill_on_drop(true)`, guard является no-op. Границы workspace проверяются по канонизированным путям: `resolve_existing_for_tool` канонизирует найденный путь, `resolve_for_write` — ближайшего существующего предка, после чего результат обязан начинаться с канонического корня.

## 6. Git: ветки/теги/stash/remote/worktree, Cargo и приложения

### 6.1 Общие helper'ы и контракт регистрации

Все 20 «продвинутых» git-инструментов живут в одном файле и используют один helper
`run_git_output`, который вызывает `run_bounded_git` из `git.rs`. Ниже — код helper'ов
целиком, один раз; в подразделах инструментов они не дублируются.

**Файл:** `crates/tool-runtime/src/tools/git_advanced.rs:754-781`

```rust
fn parse_git_input<T>(tool: &str, input: Value) -> Result<T, ToolError>
where
    T: for<'de> Deserialize<'de>,
{
    serde_json::from_value(input).map_err(|error| ToolError::InvalidInput {
        tool: tool.to_string(),
        message: error.to_string(),
    })
}

async fn run_git_output(
    ctx: &ToolContext,
    mut command: Command,
    tool: &str,
) -> Result<String, ToolError> {
    command.current_dir(&ctx.workspace_root);
    let output = run_bounded_git(&mut command)
        .await
        .map_err(|e| ToolError::Execution(format!("{tool} failed: {e}")))?;
    let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
    let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
    if !output.status.success() {
        return Err(ToolError::Execution(format!(
            "{tool} failed: {stderr}{stdout}"
        )));
    }
    Ok(stdout)
}
```

**Файл:** `crates/tool-runtime/src/tools/git.rs:724-758` — ограниченный запуск процесса git
(256 КиБ на поток, stdin = null, kill_on_drop, Job Object на Windows через `ProcessGuard`).

```rust
pub(crate) struct BoundedGitOutput {
    pub(crate) status: std::process::ExitStatus,
    pub(crate) stdout: Vec<u8>,
    pub(crate) stderr: Vec<u8>,
}

pub(crate) async fn run_bounded_git(command: &mut Command) -> std::io::Result<BoundedGitOutput> {
    command
        .kill_on_drop(true)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = command.spawn()?;
    let _process_guard =
        crate::execution_policy_profiles::ProcessGuard::attach_process_tree(&mut child)?;
    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| std::io::Error::other("git stdout unavailable"))?;
    let stderr = child
        .stderr
        .take()
        .ok_or_else(|| std::io::Error::other("git stderr unavailable"))?;
    let mut stdout_reader = tokio::io::BufReader::new(stdout);
    let mut stderr_reader = tokio::io::BufReader::new(stderr);
    let stdout = read_bounded_git(&mut stdout_reader);
    let stderr = read_bounded_git(&mut stderr_reader);
    let status = child.wait();
    let (stdout, stderr, status) = tokio::join!(stdout, stderr, status);
    Ok(BoundedGitOutput {
        status: status?,
        stdout: stdout?,
        stderr: stderr?,
    })
}
```

**Регистрация git-инструментов** — один массив кортежей, дальше цикл `registry.register`.

**Файл:** `crates/tool-runtime/src/registry.rs:645-646`

```rust
        // ======== Advanced Git Operations ========
        for (name, description, permissions, timeout) in [
```

**Файл:** `crates/tool-runtime/src/registry.rs:767-774`

```rust
        ] {
            registry.register(ToolDefinition {
                name,
                description,
                permissions,
                timeout,
            });
        }
```

**Диспетчеризация** (единственный путь и для policy, и для post-approval) —
`crates/tool-runtime/src/registry.rs:1368-1416`, полный блок:

```rust
            // Advanced Git Operations
            tools::git_advanced::BRANCH_LIST_NAME => {
                tools::git_advanced::branch_list(ctx, input).await
            }
            tools::git_advanced::BRANCH_CREATE_NAME => {
                tools::git_advanced::branch_create(ctx, input).await
            }
            tools::git_advanced::BRANCH_SWITCH_NAME => {
                tools::git_advanced::branch_switch(ctx, input).await
            }
            tools::git_advanced::BRANCH_DELETE_NAME => {
                tools::git_advanced::branch_delete(ctx, input).await
            }
            tools::git_advanced::MERGE_NAME => tools::git_advanced::merge(ctx, input).await,
            tools::git_advanced::RESET_NAME => tools::git_advanced::reset(ctx, input).await,
            tools::git_advanced::REVERT_NAME => tools::git_advanced::revert(ctx, input).await,
            tools::git_advanced::CHERRY_PICK_NAME => {
                tools::git_advanced::cherry_pick(ctx, input).await
            }
            tools::git_advanced::REBASE_NAME => tools::git_advanced::rebase(ctx, input).await,
            tools::git_advanced::TAG_LIST_NAME => tools::git_advanced::tag_list(ctx, input).await,
            tools::git_advanced::TAG_CREATE_NAME => {
                tools::git_advanced::tag_create(ctx, input).await
            }
            tools::git_advanced::TAG_DELETE_NAME => {
                tools::git_advanced::tag_delete(ctx, input).await
            }
            tools::git_advanced::STASH_LIST_NAME => {
                tools::git_advanced::stash_list(ctx, input).await
            }
            tools::git_advanced::STASH_PUSH_NAME => {
                tools::git_advanced::stash_push(ctx, input).await
            }
            tools::git_advanced::STASH_POP_NAME => tools::git_advanced::stash_pop(ctx, input).await,
            tools::git_advanced::STASH_APPLY_NAME => {
                tools::git_advanced::stash_apply(ctx, input).await
            }
            tools::git_advanced::STASH_DROP_NAME => {
                tools::git_advanced::stash_drop(ctx, input).await
            }
            tools::git_advanced::REMOTE_LIST_NAME => {
                tools::git_advanced::remote_list(ctx, input).await
            }
            tools::git_advanced::REMOTE_ADD_NAME => {
                tools::git_advanced::remote_add(ctx, input).await
            }
            tools::git_advanced::REMOTE_REMOVE_NAME => {
                tools::git_advanced::remote_remove(ctx, input).await
            }
```

**Общий таймаут и отмена** — любой зарегистрированный инструмент обёрнут в `timeout`
с константой из регистрации и в `CancellationToken`.

**Файл:** `crates/tool-runtime/src/registry.rs:1266-1274`

```rust
        let execution = self.dispatch_builtin(ctx, name, input, cancellation.clone());

        tokio::select! {
            _ = cancellation.cancelled() => Err(ToolError::Execution("tool cancelled".to_string())),
            result = tokio::time::timeout(definition.timeout, execution) => match result {
                Ok(result) => result,
                Err(_) => Err(ToolError::TimedOut(definition.timeout)),
            },
        }
```

**Риск и dry-run:** `git_rebase` — High; `git_reset` с `mode=hard` — High; всё остальное из
этого раздела — Medium по умолчанию. `dry_run` поддержан только для `git_reset`,
`git_rebase`, `git_merge`.

**Файл:** `crates/tool-runtime/src/risk.rs:83-92`

```rust
        "bash" | "git_push" | "git_rebase" | "file_delete" | "eva_workspace_run_command"
        | "run_script" | "shell" => ToolRiskLevel::High,

        // A hard reset discards uncommitted changes; soft and mixed only move
        // repository pointers/index state and retain the working tree.
        // `git_push` is already High for normal pushes and remains High for
        // force=true, so a force request can never bypass the high-risk gate.
        "git_reset" if input.get("mode").and_then(Value::as_str) == Some("hard") => {
            ToolRiskLevel::High
        }
```

**Файл:** `crates/tool-runtime/src/registry.rs:273-289`

```rust
const DRY_RUN_TOOLS: &[&str] = &[
    "write",
    "edit",
    "file_delete",
    "file_move",
    "file_copy",
    "bash",
    "shell",
    "run_script",
    "git_commit",
    "git_reset",
    "git_rebase",
    "git_push",
    "git_merge",
    "archive_create",
    "archive_extract",
];
```

---

#### `git_branch_list`
**Файл:** `crates/tool-runtime/src/tools/git_advanced.rs:67-82`
**Что делает:** Перечисляет локальные и удалённые ветки одной командой
`git branch -a --format=%(refname:short) %(objectname:short)`, отдаёт текст и массив строк.
**Регистрация (константы и запись в registry):**

```rust
// crates/tool-runtime/src/tools/git_advanced.rs:13-20
/// Stable registry identifier for listing branches.
pub const BRANCH_LIST_NAME: &str = "git_branch_list";
/// User-facing description of branch listing.
pub const BRANCH_LIST_DESCRIPTION: &str = "List local and remote git branches";
/// Permission required to list branches.
pub const BRANCH_LIST_PERMISSIONS: &[Permission] = &[Permission::GitRead];
/// Maximum runtime for a branch listing.
pub const BRANCH_LIST_TIMEOUT: Duration = Duration::from_secs(10);
```

```rust
// crates/tool-runtime/src/registry.rs:647-652
            (
                tools::git_advanced::BRANCH_LIST_NAME,
                tools::git_advanced::BRANCH_LIST_DESCRIPTION,
                tools::git_advanced::BRANCH_LIST_PERMISSIONS,
                tools::git_advanced::BRANCH_LIST_TIMEOUT,
            ),
```

**Схема аргументов:**

```rust
// crates/tool-runtime/src/manifest.rs:414
        "git_branch_list" => object(serde_json::json!({}), &[]),
```

```rust
// crates/tool-runtime/src/tools/git_advanced.rs:49-51
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct BranchListInput {}
```

**Валидация аргументов:**

```rust
// crates/tool-runtime/src/tools/git_advanced.rs:69
    let _: BranchListInput = parse_git_input(BRANCH_LIST_NAME, input)?;
```

**Исполнение:**

```rust
// crates/tool-runtime/src/tools/git_advanced.rs:67-82
/// Lists local and remote branches.
pub async fn branch_list(ctx: &ToolContext, input: Value) -> Result<ToolResult, ToolError> {
    let _: BranchListInput = parse_git_input(BRANCH_LIST_NAME, input)?;
    let mut command = Command::new("git");
    command
        .arg("branch")
        .arg("-a")
        .arg("--format=%(refname:short) %(objectname:short)");
    let stdout = run_git_output(ctx, command, BRANCH_LIST_NAME).await?;
    Ok(ToolResult {
        output: stdout.clone(),
        structured: json!({
            "branches": stdout.lines().collect::<Vec<_>>()
        }),
    })
}
```

**Ошибки и таймауты:** таймаут 10 с; ненулевой код git → `ToolError::Execution("{tool} failed: {stderr}{stdout}")`; ошибка запуска процесса → `Execution`.
**Sandbox / ограничения путей / whitelist:** путь не принимается, `current_dir` жёстко `ctx.workspace_root`; allow-list подкоманд нет — набор флагов зашит; вывод ограничен 256 КиБ.
**ОС:** Windows / macOS / Linux (нужен `git` в PATH).

---

#### `git_branch_create`
**Файл:** `crates/tool-runtime/src/tools/git_advanced.rs:84-97`
**Что делает:** Создаёт ветку `git branch <name> [<from>]` без переключения.
**Регистрация (константы и запись в registry):**

```rust
// crates/tool-runtime/src/tools/git_advanced.rs:22-29
/// Stable registry identifier for creating a branch.
pub const BRANCH_CREATE_NAME: &str = "git_branch_create";
/// User-facing description of branch creation.
pub const BRANCH_CREATE_DESCRIPTION: &str = "Create a git branch, optionally from a base reference";
/// Permission required to create a branch.
pub const BRANCH_CREATE_PERMISSIONS: &[Permission] = &[Permission::GitWrite];
/// Maximum runtime for creating a branch.
pub const BRANCH_CREATE_TIMEOUT: Duration = Duration::from_secs(10);
```

```rust
// crates/tool-runtime/src/registry.rs:653-658
            (
                tools::git_advanced::BRANCH_CREATE_NAME,
                tools::git_advanced::BRANCH_CREATE_DESCRIPTION,
                tools::git_advanced::BRANCH_CREATE_PERMISSIONS,
                tools::git_advanced::BRANCH_CREATE_TIMEOUT,
            ),
```

**Схема аргументов:**

```rust
// crates/tool-runtime/src/manifest.rs:415-418
        "git_branch_create" => object(
            serde_json::json!({"name":string("Branch name"),"from":string("Optional base reference")}),
            &["name"],
        ),
```

```rust
// crates/tool-runtime/src/tools/git_advanced.rs:53-59
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct BranchCreateInput {
    name: String,
    #[serde(default)]
    from: Option<String>,
}
```

**Валидация аргументов:**

```rust
// crates/tool-runtime/src/tools/git_advanced.rs:86
    let opts: BranchCreateInput = parse_git_input(BRANCH_CREATE_NAME, input)?;
```

Отдельной проверки значений нет: `deny_unknown_fields` + serde. Имя с ведущим `-` или `..`
не отсекается — разделителя `--` в команде тоже нет.

**Исполнение:**

```rust
// crates/tool-runtime/src/tools/git_advanced.rs:84-97
/// Creates a local branch from the current `HEAD` or an explicit base.
pub async fn branch_create(ctx: &ToolContext, input: Value) -> Result<ToolResult, ToolError> {
    let opts: BranchCreateInput = parse_git_input(BRANCH_CREATE_NAME, input)?;
    let mut command = Command::new("git");
    command.arg("branch").arg(&opts.name);
    if let Some(from) = &opts.from {
        command.arg(from);
    }
    run_git_output(ctx, command, BRANCH_CREATE_NAME).await?;
    Ok(ToolResult {
        output: format!("Branch '{}' created", opts.name),
        structured: json!({"branch": opts.name}),
    })
}
```

**Ошибки и таймауты:** 10 с; git с ненулевым кодом → `Execution`; успех подтверждается только кодом возврата git — повторная проверка существования ветки не делается.
**Sandbox / ограничения путей / whitelist:** разрешение `GitWrite`; путь не принимается; подкоманда `branch` с фиксированным набором; никакой валидации ref-name (то же ограничение, что и в остальных ветках этого файла).
**ОС:** Windows / macOS / Linux.

---

#### `git_branch_switch`
**Файл:** `crates/tool-runtime/src/tools/git_advanced.rs:99-109`
**Что делает:** Переключает рабочее дерево на существующую ветку через `git switch <name>`.
**Регистрация (константы и запись в registry):**

```rust
// crates/tool-runtime/src/tools/git_advanced.rs:31-38
/// Stable registry identifier for switching branches.
pub const BRANCH_SWITCH_NAME: &str = "git_branch_switch";
/// User-facing description of branch switching.
pub const BRANCH_SWITCH_DESCRIPTION: &str = "Switch to an existing git branch";
/// Permission required to switch branches.
pub const BRANCH_SWITCH_PERMISSIONS: &[Permission] = &[Permission::GitWrite];
/// Maximum runtime for switching branches.
pub const BRANCH_SWITCH_TIMEOUT: Duration = Duration::from_secs(10);
```

```rust
// crates/tool-runtime/src/registry.rs:659-664
            (
                tools::git_advanced::BRANCH_SWITCH_NAME,
                tools::git_advanced::BRANCH_SWITCH_DESCRIPTION,
                tools::git_advanced::BRANCH_SWITCH_PERMISSIONS,
                tools::git_advanced::BRANCH_SWITCH_TIMEOUT,
            ),
```

**Схема аргументов:**

```rust
// crates/tool-runtime/src/manifest.rs:419-421
        "git_branch_switch" | "git_branch_delete" => {
            object(serde_json::json!({"name":string("Branch name")}), &["name"])
        }
```

```rust
// crates/tool-runtime/src/tools/git_advanced.rs:61-65
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct BranchNameInput {
    name: String,
}
```

**Валидация аргументов:**

```rust
// crates/tool-runtime/src/tools/git_advanced.rs:101
    let opts: BranchNameInput = parse_git_input(BRANCH_SWITCH_NAME, input)?;
```

**Исполнение:**

```rust
// crates/tool-runtime/src/tools/git_advanced.rs:99-109
/// Switches the working tree to an existing branch.
pub async fn branch_switch(ctx: &ToolContext, input: Value) -> Result<ToolResult, ToolError> {
    let opts: BranchNameInput = parse_git_input(BRANCH_SWITCH_NAME, input)?;
    let mut command = Command::new("git");
    command.arg("switch").arg(&opts.name);
    run_git_output(ctx, command, BRANCH_SWITCH_NAME).await?;
    Ok(ToolResult {
        output: format!("Switched to branch '{}'", opts.name),
        structured: json!({"branch": opts.name}),
    })
}
```

**Ошибки и таймауты:** 10 с; грязное дерево/неизвестная ветка → git вернёт код ≠ 0 → `Execution` с stderr.
**Sandbox / ограничения путей / whitelist:** `GitWrite`; путь не принимается; используется `git switch` (не `checkout`), поэтому нужен git ≥ 2.23.
**ОС:** Windows / macOS / Linux.

---

#### `git_branch_delete`
**Файл:** `crates/tool-runtime/src/tools/git_advanced.rs:111-121`
**Что делает:** Удаляет локальную ветку только «безопасным» `git branch -d` (неслитые ветки не удаляются).
**Регистрация (константы и запись в registry):**

```rust
// crates/tool-runtime/src/tools/git_advanced.rs:40-47
/// Stable registry identifier for deleting a branch.
pub const BRANCH_DELETE_NAME: &str = "git_branch_delete";
/// User-facing description of branch deletion.
pub const BRANCH_DELETE_DESCRIPTION: &str = "Delete a local git branch";
/// Permission required to delete a branch.
pub const BRANCH_DELETE_PERMISSIONS: &[Permission] = &[Permission::GitWrite];
/// Maximum runtime for deleting a branch.
pub const BRANCH_DELETE_TIMEOUT: Duration = Duration::from_secs(10);
```

```rust
// crates/tool-runtime/src/registry.rs:665-670
            (
                tools::git_advanced::BRANCH_DELETE_NAME,
                tools::git_advanced::BRANCH_DELETE_DESCRIPTION,
                tools::git_advanced::BRANCH_DELETE_PERMISSIONS,
                tools::git_advanced::BRANCH_DELETE_TIMEOUT,
            ),
```

**Схема аргументов:**

```rust
// crates/tool-runtime/src/manifest.rs:419-421
        "git_branch_switch" | "git_branch_delete" => {
            object(serde_json::json!({"name":string("Branch name")}), &["name"])
        }
```

```rust
// crates/tool-runtime/src/tools/git_advanced.rs:61-65
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct BranchNameInput {
    name: String,
}
```

**Валидация аргументов:**

```rust
// crates/tool-runtime/src/tools/git_advanced.rs:113
    let opts: BranchNameInput = parse_git_input(BRANCH_DELETE_NAME, input)?;
```

**Исполнение:**

```rust
// crates/tool-runtime/src/tools/git_advanced.rs:111-121
/// Deletes a local branch.
pub async fn branch_delete(ctx: &ToolContext, input: Value) -> Result<ToolResult, ToolError> {
    let opts: BranchNameInput = parse_git_input(BRANCH_DELETE_NAME, input)?;
    let mut command = Command::new("git");
    command.args(["branch", "-d"]).arg(&opts.name);
    run_git_output(ctx, command, BRANCH_DELETE_NAME).await?;
    Ok(ToolResult {
        output: format!("Branch '{}' deleted", opts.name),
        structured: json!({"branch": opts.name}),
    })
}
```

**Ошибки и таймауты:** 10 с; неслитая ветка → git откажет кодом ≠ 0 → `Execution` (force-удаления `-D` в инструменте нет).
**Sandbox / ограничения путей / whitelist:** `GitWrite`; удаляется только локальная ветка, remote-ветки не трогаются.
**ОС:** Windows / macOS / Linux.

---

#### `git_merge`
**Файл:** `crates/tool-runtime/src/tools/git_advanced.rs:145-188`
**Что делает:** Вливает `branch` в текущую ветку; опционально `--no-ff` и `-s <strategy>`.
**Регистрация (константы и запись в registry):**

```rust
// crates/tool-runtime/src/tools/git_advanced.rs:127-134
/// Stable registry identifier for branch merges.
pub const MERGE_NAME: &str = "git_merge";
/// User-facing description of the merge operation.
pub const MERGE_DESCRIPTION: &str = "Merge a branch into the current branch";
/// Permission required to merge repository branches.
pub const MERGE_PERMISSIONS: &[Permission] = &[Permission::GitWrite];
/// Maximum runtime for a branch merge.
pub const MERGE_TIMEOUT: Duration = Duration::from_secs(30);
```

```rust
// crates/tool-runtime/src/registry.rs:671-676
            (
                tools::git_advanced::MERGE_NAME,
                tools::git_advanced::MERGE_DESCRIPTION,
                tools::git_advanced::MERGE_PERMISSIONS,
                tools::git_advanced::MERGE_TIMEOUT,
            ),
```

**Схема аргументов:**

```rust
// crates/tool-runtime/src/manifest.rs:422-425
        "git_merge" => object(
            serde_json::json!({"branch":string("Branch to merge"),"strategy":string("Optional merge strategy"),"no_ff":{"type":"boolean"}}),
            &["branch"],
        ),
```

```rust
// crates/tool-runtime/src/tools/git_advanced.rs:136-143
#[derive(Debug, Deserialize)]
struct MergeInput {
    branch: String,
    #[serde(default)]
    strategy: Option<String>, // "recursive" | "resolve" | "ours" | "theirs"
    #[serde(default)]
    no_ff: bool,
}
```

**Валидация аргументов:**

```rust
// crates/tool-runtime/src/tools/git_advanced.rs:147-150
    let opts: MergeInput = serde_json::from_value(input).map_err(|e| ToolError::InvalidInput {
        tool: MERGE_NAME.to_string(),
        message: e.to_string(),
    })?;
```

`deny_unknown_fields` здесь нет; `strategy` не проверяется по списку из комментария — любое
значение уходит в `git merge -s <strategy>`.

**Исполнение:**

```rust
// crates/tool-runtime/src/tools/git_advanced.rs:145-188
/// Merges the requested branch into the current branch.
pub async fn merge(ctx: &ToolContext, input: Value) -> Result<ToolResult, ToolError> {
    let opts: MergeInput = serde_json::from_value(input).map_err(|e| ToolError::InvalidInput {
        tool: MERGE_NAME.to_string(),
        message: e.to_string(),
    })?;

    let mut cmd = Command::new("git");
    cmd.arg("merge");

    if opts.no_ff {
        cmd.arg("--no-ff");
    }

    if let Some(strategy) = &opts.strategy {
        cmd.arg("-s").arg(strategy);
    }

    cmd.arg(&opts.branch);

    cmd.current_dir(&ctx.workspace_root);
    let output = run_bounded_git(&mut cmd)
        .await
        .map_err(|e| ToolError::Execution(format!("git merge failed: {e}")))?;

    let stdout = String::from_utf8_lossy(&output.stdout).into_owned();

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(ToolError::Execution(format!(
            "git merge failed: {}\n{}",
            stderr, stdout
        )));
    }

    Ok(ToolResult {
        output: stdout.clone(),
        structured: json!({
            "action": "merge",
            "branch": opts.branch,
            "success": true
        }),
    })
}
```

**Ошибки и таймауты:** 30 с; конфликт/ненулевой код → `Execution` (конфликт остаётся в рабочем дереве как merge-состояние, инструмент его не откатывает); поддержан `dry_run` (registry.rs:273-289) — тогда возвращается превью без вызова git.
**Sandbox / ограничения путей / whitelist:** `GitWrite`; обязательно `current_dir = ctx.workspace_root`; закрытого allow-list стратегий нет, но аргументы передаются списком, а не строкой оболочки.
**ОС:** Windows / macOS / Linux.

---

#### `git_reset`
**Файл:** `crates/tool-runtime/src/tools/git_advanced.rs:214-257`
**Что делает:** `git reset --soft|--mixed|--hard <commit>`; `hard` отбрасывает незакоммиченные изменения.
**Регистрация (константы и запись в registry):**

```rust
// crates/tool-runtime/src/tools/git_advanced.rs:194-201
/// Stable registry identifier for resetting repository state.
pub const RESET_NAME: &str = "git_reset";
/// User-facing description of the reset operation.
pub const RESET_DESCRIPTION: &str = "Reset HEAD to a previous commit (soft/mixed/hard)";
/// Permission required to reset repository state.
pub const RESET_PERMISSIONS: &[Permission] = &[Permission::GitWrite];
/// Maximum runtime for a repository reset.
pub const RESET_TIMEOUT: Duration = Duration::from_secs(15);
```

```rust
// crates/tool-runtime/src/registry.rs:677-682
            (
                tools::git_advanced::RESET_NAME,
                tools::git_advanced::RESET_DESCRIPTION,
                tools::git_advanced::RESET_PERMISSIONS,
                tools::git_advanced::RESET_TIMEOUT,
            ),
```

**Схема аргументов:**

```rust
// crates/tool-runtime/src/manifest.rs:426-429
        "git_reset" => object(
            serde_json::json!({"commit":string("Target revision"),"mode":string("soft, mixed, or hard")}),
            &["commit"],
        ),
```

```rust
// crates/tool-runtime/src/tools/git_advanced.rs:203-212
#[derive(Debug, Deserialize)]
struct ResetInput {
    commit: String,
    #[serde(default = "default_mode")]
    mode: String, // "soft" | "mixed" | "hard"
}

fn default_mode() -> String {
    "mixed".to_string()
}
```

**Валидация аргументов:**

```rust
// crates/tool-runtime/src/tools/git_advanced.rs:222-227
    if !matches!(opts.mode.as_str(), "soft" | "mixed" | "hard") {
        return Err(ToolError::InvalidInput {
            tool: RESET_NAME.to_string(),
            message: format!("invalid mode '{}', expected: soft|mixed|hard", opts.mode),
        });
    }
```

`commit` не проверяется (ведущий `-` не отсекается, `--` не ставится); `dry_run` принимается.

**Исполнение:**

```rust
// crates/tool-runtime/src/tools/git_advanced.rs:214-257
/// Moves `HEAD` to the selected reference using the requested reset mode.
/// A hard reset discards uncommitted changes and requires explicit authorization.
pub async fn reset(ctx: &ToolContext, input: Value) -> Result<ToolResult, ToolError> {
    let opts: ResetInput = serde_json::from_value(input).map_err(|e| ToolError::InvalidInput {
        tool: RESET_NAME.to_string(),
        message: e.to_string(),
    })?;

    if !matches!(opts.mode.as_str(), "soft" | "mixed" | "hard") {
        return Err(ToolError::InvalidInput {
            tool: RESET_NAME.to_string(),
            message: format!("invalid mode '{}', expected: soft|mixed|hard", opts.mode),
        });
    }

    let mut command = Command::new("git");
    command
        .arg("reset")
        .arg(format!("--{}", opts.mode))
        .arg(&opts.commit)
        .current_dir(&ctx.workspace_root);
    let output = run_bounded_git(&mut command)
        .await
        .map_err(|e| ToolError::Execution(format!("git reset failed: {e}")))?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(ToolError::Execution(format!(
            "git reset failed: {}",
            stderr
        )));
    }

    let stdout = String::from_utf8_lossy(&output.stdout).to_string();

    Ok(ToolResult {
        output: stdout.clone(),
        structured: json!({
            "action": "reset",
            "commit": opts.commit,
            "mode": opts.mode
        }),
    })
}
```

**Ошибки и таймауты:** 15 с; неверный `mode` → `InvalidInput` до запуска; неудачный reset → `Execution`; `mode=hard` классифицируется как High-риск и требует approval по политике; поддержан `dry_run`.
**Sandbox / ограничения путей / whitelist:** `GitWrite`; allow-list ровно три режима; рабочая директория — только `ctx.workspace_root`.
**ОС:** Windows / macOS / Linux.

---

#### `git_revert`
**Файл:** `crates/tool-runtime/src/tools/git_advanced.rs:280-316`
**Что делает:** Создаёт коммит, отменяющий изменения выбранного коммита (`git revert --no-edit <commit>`).
**Регистрация (константы и запись в registry):**

```rust
// crates/tool-runtime/src/tools/git_advanced.rs:263-271
/// Stable registry identifier for reverting a commit.
pub const REVERT_NAME: &str = "git_revert";
/// User-facing description of the revert operation.
pub const REVERT_DESCRIPTION: &str =
    "Create a new commit that undoes changes from a previous commit";
/// Permission required to create a revert commit.
pub const REVERT_PERMISSIONS: &[Permission] = &[Permission::GitWrite];
/// Maximum runtime for a revert operation.
pub const REVERT_TIMEOUT: Duration = Duration::from_secs(20);
```

```rust
// crates/tool-runtime/src/registry.rs:683-688
            (
                tools::git_advanced::REVERT_NAME,
                tools::git_advanced::REVERT_DESCRIPTION,
                tools::git_advanced::REVERT_PERMISSIONS,
                tools::git_advanced::REVERT_TIMEOUT,
            ),
```

**Схема аргументов:**

```rust
// crates/tool-runtime/src/manifest.rs:430-433
        "git_revert" => object(
            serde_json::json!({"commit":string("Commit to revert"),"message":string("Optional commit message")}),
            &["commit"],
        ),
```

```rust
// crates/tool-runtime/src/tools/git_advanced.rs:273-278
#[derive(Debug, Deserialize)]
struct RevertInput {
    commit: String,
    #[serde(default)]
    message: Option<String>,
}
```

**Валидация аргументов:**

```rust
// crates/tool-runtime/src/tools/git_advanced.rs:282-285
    let opts: RevertInput = serde_json::from_value(input).map_err(|e| ToolError::InvalidInput {
        tool: REVERT_NAME.to_string(),
        message: e.to_string(),
    })?;
```

**Исполнение:**

```rust
// crates/tool-runtime/src/tools/git_advanced.rs:280-316
/// Creates a new commit that reverses the selected commit's changes.
pub async fn revert(ctx: &ToolContext, input: Value) -> Result<ToolResult, ToolError> {
    let opts: RevertInput = serde_json::from_value(input).map_err(|e| ToolError::InvalidInput {
        tool: REVERT_NAME.to_string(),
        message: e.to_string(),
    })?;

    let mut cmd = Command::new("git");
    cmd.arg("revert").arg("--no-edit").arg(&opts.commit);

    if let Some(msg) = opts.message {
        cmd.arg("-m").arg(msg);
    }

    cmd.current_dir(&ctx.workspace_root);
    let output = run_bounded_git(&mut cmd)
        .await
        .map_err(|e| ToolError::Execution(format!("git revert failed: {e}")))?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(ToolError::Execution(format!(
            "git revert failed: {}",
            stderr
        )));
    }

    let stdout = String::from_utf8_lossy(&output.stdout).to_string();

    Ok(ToolResult {
        output: stdout.clone(),
        structured: json!({
            "action": "revert",
            "commit": opts.commit
        }),
    })
}
```

**Ошибки и таймауты:** 20 с; конфликт → `Execution`, revert-состояние остаётся в дереве; `dry_run` не поддержан.
**Sandbox / ограничения путей / whitelist:** `GitWrite`; известное ограничение: поле `message` транслируется в `-m` **после** коммита, а в `git revert` `-m` — это выбор mainline-родителя для merge-коммита, а не сообщение, поэтому передача `message` для обычного коммита приводит к ошибке git.
**ОС:** Windows / macOS / Linux.

---

#### `git_cherry_pick`
**Файл:** `crates/tool-runtime/src/tools/git_advanced.rs:336-370`
**Что делает:** Применяет один коммит из другой ветки в текущую (`git cherry-pick <commit>`).
**Регистрация (константы и запись в registry):**

```rust
// crates/tool-runtime/src/tools/git_advanced.rs:322-329
/// Stable registry identifier for applying another commit.
pub const CHERRY_PICK_NAME: &str = "git_cherry_pick";
/// User-facing description of the cherry-pick operation.
pub const CHERRY_PICK_DESCRIPTION: &str = "Apply a commit from another branch";
/// Permission required to apply a commit to the current branch.
pub const CHERRY_PICK_PERMISSIONS: &[Permission] = &[Permission::GitWrite];
/// Maximum runtime for a cherry-pick operation.
pub const CHERRY_PICK_TIMEOUT: Duration = Duration::from_secs(20);
```

```rust
// crates/tool-runtime/src/registry.rs:689-694
            (
                tools::git_advanced::CHERRY_PICK_NAME,
                tools::git_advanced::CHERRY_PICK_DESCRIPTION,
                tools::git_advanced::CHERRY_PICK_PERMISSIONS,
                tools::git_advanced::CHERRY_PICK_TIMEOUT,
            ),
```

**Схема аргументов:**

```rust
// crates/tool-runtime/src/manifest.rs:434-437
        "git_cherry_pick" => object(
            serde_json::json!({"commit":string("Commit to apply")}),
            &["commit"],
        ),
```

```rust
// crates/tool-runtime/src/tools/git_advanced.rs:331-334
#[derive(Debug, Deserialize)]
struct CherryPickInput {
    commit: String,
}
```

**Валидация аргументов:**

```rust
// crates/tool-runtime/src/tools/git_advanced.rs:338-342
    let opts: CherryPickInput =
        serde_json::from_value(input).map_err(|e| ToolError::InvalidInput {
            tool: CHERRY_PICK_NAME.to_string(),
            message: e.to_string(),
        })?;
```

**Исполнение:**

```rust
// crates/tool-runtime/src/tools/git_advanced.rs:336-370
/// Applies the selected commit to the current branch.
pub async fn cherry_pick(ctx: &ToolContext, input: Value) -> Result<ToolResult, ToolError> {
    let opts: CherryPickInput =
        serde_json::from_value(input).map_err(|e| ToolError::InvalidInput {
            tool: CHERRY_PICK_NAME.to_string(),
            message: e.to_string(),
        })?;

    let mut command = Command::new("git");
    command
        .arg("cherry-pick")
        .arg(&opts.commit)
        .current_dir(&ctx.workspace_root);
    let output = run_bounded_git(&mut command)
        .await
        .map_err(|e| ToolError::Execution(format!("git cherry-pick failed: {e}")))?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(ToolError::Execution(format!(
            "git cherry-pick failed: {}",
            stderr
        )));
    }

    let stdout = String::from_utf8_lossy(&output.stdout).to_string();

    Ok(ToolResult {
        output: stdout.clone(),
        structured: json!({
            "action": "cherry_pick",
            "commit": opts.commit
        }),
    })
}
```

**Ошибки и таймауты:** 20 с; конфликт → `Execution` (состояние cherry-pick не сбрасывается); `dry_run` не поддержан.
**Sandbox / ограничения путей / whitelist:** `GitWrite`; принимается ровно один коммит, диапазоны (`a..b`) не документированы, но синтаксически пройдут в git.
**ОС:** Windows / macOS / Linux.

---

#### `git_rebase`
**Файл:** `crates/tool-runtime/src/tools/git_advanced.rs:392-431`
**Что делает:** Перебазирует текущую ветку на `onto` (`git rebase [-i] <onto>`).
**Регистрация (константы и запись в registry):**

```rust
// crates/tool-runtime/src/tools/git_advanced.rs:376-383
/// Stable registry identifier for rebasing the current branch.
pub const REBASE_NAME: &str = "git_rebase";
/// User-facing description of the rebase operation.
pub const REBASE_DESCRIPTION: &str = "Rebase current branch onto another branch";
/// Permission required to rewrite local branch history.
pub const REBASE_PERMISSIONS: &[Permission] = &[Permission::GitWrite];
/// Maximum runtime for a rebase operation.
pub const REBASE_TIMEOUT: Duration = Duration::from_secs(30);
```

```rust
// crates/tool-runtime/src/registry.rs:695-700
            (
                tools::git_advanced::REBASE_NAME,
                tools::git_advanced::REBASE_DESCRIPTION,
                tools::git_advanced::REBASE_PERMISSIONS,
                tools::git_advanced::REBASE_TIMEOUT,
            ),
```

**Схема аргументов:**

```rust
// crates/tool-runtime/src/manifest.rs:438-441
        "git_rebase" => object(
            serde_json::json!({"onto":string("Base revision to rebase onto"),"interactive":{"type":"boolean"}}),
            &["onto"],
        ),
```

```rust
// crates/tool-runtime/src/tools/git_advanced.rs:385-390
#[derive(Debug, Deserialize)]
struct RebaseInput {
    onto: String,
    #[serde(default)]
    interactive: bool,
}
```

**Валидация аргументов:**

```rust
// crates/tool-runtime/src/tools/git_advanced.rs:394-397
    let opts: RebaseInput = serde_json::from_value(input).map_err(|e| ToolError::InvalidInput {
        tool: REBASE_NAME.to_string(),
        message: e.to_string(),
    })?;
```

**Исполнение:**

```rust
// crates/tool-runtime/src/tools/git_advanced.rs:392-431
/// Rebases the current branch onto the requested base reference.
pub async fn rebase(ctx: &ToolContext, input: Value) -> Result<ToolResult, ToolError> {
    let opts: RebaseInput = serde_json::from_value(input).map_err(|e| ToolError::InvalidInput {
        tool: REBASE_NAME.to_string(),
        message: e.to_string(),
    })?;

    let mut cmd = Command::new("git");
    cmd.arg("rebase");

    if opts.interactive {
        cmd.arg("-i");
    }

    cmd.arg(&opts.onto);

    cmd.current_dir(&ctx.workspace_root);
    let output = run_bounded_git(&mut cmd)
        .await
        .map_err(|e| ToolError::Execution(format!("git rebase failed: {e}")))?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(ToolError::Execution(format!(
            "git rebase failed: {}",
            stderr
        )));
    }

    let stdout = String::from_utf8_lossy(&output.stdout).to_string();

    Ok(ToolResult {
        output: stdout.clone(),
        structured: json!({
            "action": "rebase",
            "onto": opts.onto,
            "interactive": opts.interactive
        }),
    })
}
```

**Ошибки и таймауты:** 30 с; конфликт → `Execution` (rebase остаётся незавершённым); риск High; поддержан `dry_run`.
**Sandbox / ограничения путей / whitelist:** `GitWrite`; `interactive: true` запускает `git rebase -i` при `stdin = null`, то есть редактор недоступен — такой вызов практически гарантированно завершится ошибкой или по таймауту.
**ОС:** Windows / macOS / Linux.

---

#### `git_tag_list`
**Файл:** `crates/tool-runtime/src/tools/git_advanced.rs:478-490`
**Что делает:** Перечисляет локальные теги (`git tag --list`).
**Регистрация (константы и запись в registry):**

```rust
// crates/tool-runtime/src/tools/git_advanced.rs:437-444
/// Stable registry identifier for listing tags.
pub const TAG_LIST_NAME: &str = "git_tag_list";
/// User-facing description of tag listing.
pub const TAG_LIST_DESCRIPTION: &str = "List repository tags";
/// Permission required to list tags.
pub const TAG_LIST_PERMISSIONS: &[Permission] = &[Permission::GitRead];
/// Maximum runtime for a tag listing.
pub const TAG_LIST_TIMEOUT: Duration = Duration::from_secs(15);
```

```rust
// crates/tool-runtime/src/registry.rs:701-706
            (
                tools::git_advanced::TAG_LIST_NAME,
                tools::git_advanced::TAG_LIST_DESCRIPTION,
                tools::git_advanced::TAG_LIST_PERMISSIONS,
                tools::git_advanced::TAG_LIST_TIMEOUT,
            ),
```

**Схема аргументов:**

```rust
// crates/tool-runtime/src/manifest.rs:442
        "git_tag_list" => object(serde_json::json!({}), &[]),
```

```rust
// crates/tool-runtime/src/tools/git_advanced.rs:464-466
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct TagListInput {}
```

**Валидация аргументов:**

```rust
// crates/tool-runtime/src/tools/git_advanced.rs:480
    let _: TagListInput = parse_git_input(TAG_LIST_NAME, input)?;
```

**Исполнение:**

```rust
// crates/tool-runtime/src/tools/git_advanced.rs:478-490
/// Lists local repository tags.
pub async fn tag_list(ctx: &ToolContext, input: Value) -> Result<ToolResult, ToolError> {
    let _: TagListInput = parse_git_input(TAG_LIST_NAME, input)?;
    let mut command = Command::new("git");
    command.args(["tag", "--list"]);
    let stdout = run_git_output(ctx, command, TAG_LIST_NAME).await?;
    Ok(ToolResult {
        output: stdout.clone(),
        structured: json!({
            "tags": stdout.lines().collect::<Vec<_>>()
        }),
    })
}
```

**Ошибки и таймауты:** 15 с; любой ненулевой код → `Execution`; список не ограничен по количеству строк, но ограничен 256 КиБ вывода.
**Sandbox / ограничения путей / whitelist:** `GitRead`; аргументы не принимаются, подкоманда фиксирована.
**ОС:** Windows / macOS / Linux.

---

#### `git_tag_create`
**Файл:** `crates/tool-runtime/src/tools/git_advanced.rs:492-510`
**Что делает:** Создаёт тег: без `message` — легковесный (`git tag <name> [<commit>]`), с `message` — аннотированный (`-a <name> -m <msg> [<commit>]`).
**Регистрация (константы и запись в registry):**

```rust
// crates/tool-runtime/src/tools/git_advanced.rs:446-453
/// Stable registry identifier for creating a tag.
pub const TAG_CREATE_NAME: &str = "git_tag_create";
/// User-facing description of tag creation.
pub const TAG_CREATE_DESCRIPTION: &str = "Create a lightweight or annotated git tag";
/// Permission required to create a tag.
pub const TAG_CREATE_PERMISSIONS: &[Permission] = &[Permission::GitWrite];
/// Maximum runtime for creating a tag.
pub const TAG_CREATE_TIMEOUT: Duration = Duration::from_secs(15);
```

```rust
// crates/tool-runtime/src/registry.rs:707-712
            (
                tools::git_advanced::TAG_CREATE_NAME,
                tools::git_advanced::TAG_CREATE_DESCRIPTION,
                tools::git_advanced::TAG_CREATE_PERMISSIONS,
                tools::git_advanced::TAG_CREATE_TIMEOUT,
            ),
```

**Схема аргументов:**

```rust
// crates/tool-runtime/src/manifest.rs:443-446
        "git_tag_create" => object(
            serde_json::json!({"name":string("Tag name"),"commit":string("Optional target revision"),"message":string("Optional annotated tag message")}),
            &["name"],
        ),
```

```rust
// crates/tool-runtime/src/tools/git_advanced.rs:468-476
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct TagCreateInput {
    name: String,
    #[serde(default)]
    commit: Option<String>,
    #[serde(default)]
    message: Option<String>,
}
```

**Валидация аргументов:**

```rust
// crates/tool-runtime/src/tools/git_advanced.rs:494
    let opts: TagCreateInput = parse_git_input(TAG_CREATE_NAME, input)?;
```

**Исполнение:**

```rust
// crates/tool-runtime/src/tools/git_advanced.rs:492-510
/// Creates a lightweight or annotated local tag.
pub async fn tag_create(ctx: &ToolContext, input: Value) -> Result<ToolResult, ToolError> {
    let opts: TagCreateInput = parse_git_input(TAG_CREATE_NAME, input)?;
    let mut command = Command::new("git");
    command.arg("tag");
    if let Some(message) = &opts.message {
        command.args(["-a", &opts.name, "-m", message]);
    } else {
        command.arg(&opts.name);
    }
    if let Some(commit) = &opts.commit {
        command.arg(commit);
    }
    run_git_output(ctx, command, TAG_CREATE_NAME).await?;
    Ok(ToolResult {
        output: format!("Tag '{}' created", opts.name),
        structured: json!({"tag": opts.name}),
    })
}
```

**Ошибки и таймауты:** 15 с; существующий тег → git код ≠ 0 → `Execution`; `--force` не используется.
**Sandbox / ограничения путей / whitelist:** `GitWrite`; только локальный тег, `git push --tags` не выполняется; имя тега не валидируется.
**ОС:** Windows / macOS / Linux.

---

#### `git_tag_delete`
**Файл:** `crates/tool-runtime/src/tools/git_advanced.rs:512-522`
**Что делает:** Удаляет локальный тег (`git tag -d <name>`).
**Регистрация (константы и запись в registry):**

```rust
// crates/tool-runtime/src/tools/git_advanced.rs:455-462
/// Stable registry identifier for deleting a tag.
pub const TAG_DELETE_NAME: &str = "git_tag_delete";
/// User-facing description of tag deletion.
pub const TAG_DELETE_DESCRIPTION: &str = "Delete a local git tag";
/// Permission required to delete a tag.
pub const TAG_DELETE_PERMISSIONS: &[Permission] = &[Permission::GitWrite];
/// Maximum runtime for deleting a tag.
pub const TAG_DELETE_TIMEOUT: Duration = Duration::from_secs(15);
```

```rust
// crates/tool-runtime/src/registry.rs:713-718
            (
                tools::git_advanced::TAG_DELETE_NAME,
                tools::git_advanced::TAG_DELETE_DESCRIPTION,
                tools::git_advanced::TAG_DELETE_PERMISSIONS,
                tools::git_advanced::TAG_DELETE_TIMEOUT,
            ),
```

**Схема аргументов:**

```rust
// crates/tool-runtime/src/manifest.rs:447
        "git_tag_delete" => object(serde_json::json!({"name":string("Tag name")}), &["name"]),
```

```rust
// crates/tool-runtime/src/tools/git_advanced.rs:524-528
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct TagNameInput {
    name: String,
}
```

**Валидация аргументов:**

```rust
// crates/tool-runtime/src/tools/git_advanced.rs:514
    let opts: TagNameInput = parse_git_input(TAG_DELETE_NAME, input)?;
```

**Исполнение:**

```rust
// crates/tool-runtime/src/tools/git_advanced.rs:512-522
/// Deletes a local tag.
pub async fn tag_delete(ctx: &ToolContext, input: Value) -> Result<ToolResult, ToolError> {
    let opts: TagNameInput = parse_git_input(TAG_DELETE_NAME, input)?;
    let mut command = Command::new("git");
    command.args(["tag", "-d"]).arg(&opts.name);
    let stdout = run_git_output(ctx, command, TAG_DELETE_NAME).await?;
    Ok(ToolResult {
        output: stdout,
        structured: json!({"tag": opts.name}),
    })
}
```

**Ошибки и таймауты:** 15 с; отсутствующий тег → `Execution`; `output` — это stdout git (обычно `Deleted tag 'x'`).
**Sandbox / ограничения путей / whitelist:** `GitWrite`; удаляется только локальный тег, remote-теги не затрагиваются.
**ОС:** Windows / macOS / Linux.

---

#### `git_stash_list`
**Файл:** `crates/tool-runtime/src/tools/git_advanced.rs:599-611`
**Что делает:** Перечисляет stash-записи (`git stash list`).
**Регистрация (константы и запись в registry):**

```rust
// crates/tool-runtime/src/tools/git_advanced.rs:534-541
/// Stable registry identifier for listing stashes.
pub const STASH_LIST_NAME: &str = "git_stash_list";
/// User-facing description of stash listing.
pub const STASH_LIST_DESCRIPTION: &str = "List repository stashes";
/// Permission required to list stashes.
pub const STASH_LIST_PERMISSIONS: &[Permission] = &[Permission::GitRead];
/// Maximum runtime for a stash listing.
pub const STASH_LIST_TIMEOUT: Duration = Duration::from_secs(20);
```

```rust
// crates/tool-runtime/src/registry.rs:719-724
            (
                tools::git_advanced::STASH_LIST_NAME,
                tools::git_advanced::STASH_LIST_DESCRIPTION,
                tools::git_advanced::STASH_LIST_PERMISSIONS,
                tools::git_advanced::STASH_LIST_TIMEOUT,
            ),
```

**Схема аргументов:**

```rust
// crates/tool-runtime/src/manifest.rs:448
        "git_stash_list" => object(serde_json::json!({}), &[]),
```

```rust
// crates/tool-runtime/src/tools/git_advanced.rs:579-581
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct StashListInput {}
```

**Валидация аргументов:**

```rust
// crates/tool-runtime/src/tools/git_advanced.rs:601
    let _: StashListInput = parse_git_input(STASH_LIST_NAME, input)?;
```

**Исполнение:**

```rust
// crates/tool-runtime/src/tools/git_advanced.rs:599-611
/// Lists repository stashes.
pub async fn stash_list(ctx: &ToolContext, input: Value) -> Result<ToolResult, ToolError> {
    let _: StashListInput = parse_git_input(STASH_LIST_NAME, input)?;
    let mut command = Command::new("git");
    command.args(["stash", "list"]);
    let stdout = run_git_output(ctx, command, STASH_LIST_NAME).await?;
    Ok(ToolResult {
        output: stdout.clone(),
        structured: json!({
            "stashes": stdout.lines().collect::<Vec<_>>()
        }),
    })
}
```

**Ошибки и таймауты:** 20 с; ненулевой код → `Execution`.
**Sandbox / ограничения путей / whitelist:** `GitRead`; аргументы не принимаются.
**ОС:** Windows / macOS / Linux.

---

#### `git_stash_push`
**Файл:** `crates/tool-runtime/src/tools/git_advanced.rs:613-629`
**Что делает:** Сохраняет изменения рабочего дерева в новый stash, при `include_untracked` с `--include-untracked`.
**Регистрация (константы и запись в registry):**

```rust
// crates/tool-runtime/src/tools/git_advanced.rs:543-550
/// Stable registry identifier for saving a stash.
pub const STASH_PUSH_NAME: &str = "git_stash_push";
/// User-facing description of saving a stash.
pub const STASH_PUSH_DESCRIPTION: &str = "Save working tree changes to a new stash";
/// Permission required to save a stash.
pub const STASH_PUSH_PERMISSIONS: &[Permission] = &[Permission::GitWrite];
/// Maximum runtime for saving a stash.
pub const STASH_PUSH_TIMEOUT: Duration = Duration::from_secs(20);
```

```rust
// crates/tool-runtime/src/registry.rs:725-730
            (
                tools::git_advanced::STASH_PUSH_NAME,
                tools::git_advanced::STASH_PUSH_DESCRIPTION,
                tools::git_advanced::STASH_PUSH_PERMISSIONS,
                tools::git_advanced::STASH_PUSH_TIMEOUT,
            ),
```

**Схема аргументов:**

```rust
// crates/tool-runtime/src/manifest.rs:449-452
        "git_stash_push" => object(
            serde_json::json!({"message":string("Optional stash message"),"include_untracked":{"type":"boolean"}}),
            &[],
        ),
```

```rust
// crates/tool-runtime/src/tools/git_advanced.rs:583-590
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct StashPushInput {
    #[serde(default)]
    message: Option<String>,
    #[serde(default)]
    include_untracked: bool,
}
```

**Валидация аргументов:**

```rust
// crates/tool-runtime/src/tools/git_advanced.rs:615
    let opts: StashPushInput = parse_git_input(STASH_PUSH_NAME, input)?;
```

**Исполнение:**

```rust
// crates/tool-runtime/src/tools/git_advanced.rs:613-629
/// Saves current working tree changes to a new stash.
pub async fn stash_push(ctx: &ToolContext, input: Value) -> Result<ToolResult, ToolError> {
    let opts: StashPushInput = parse_git_input(STASH_PUSH_NAME, input)?;
    let mut command = Command::new("git");
    command.args(["stash", "push"]);
    if opts.include_untracked {
        command.arg("--include-untracked");
    }
    if let Some(message) = &opts.message {
        command.args(["-m", message]);
    }
    let stdout = run_git_output(ctx, command, STASH_PUSH_NAME).await?;
    Ok(ToolResult {
        output: stdout,
        structured: json!({"include_untracked": opts.include_untracked}),
    })
}
```

**Ошибки и таймауты:** 20 с; «нечего сохранять» → git код 0 и текст `No local changes to save`, инструмент это не считает ошибкой.
**Sandbox / ограничения путей / whitelist:** `GitWrite`; `--all`/`--patch` недоступны, можно выбрать только `--include-untracked`.
**ОС:** Windows / macOS / Linux.

---

#### `git_stash_pop`
**Файл:** `crates/tool-runtime/src/tools/git_advanced.rs:631-634`
**Что делает:** Применяет stash и удаляет его из списка (`git stash pop [<index>]`).
**Регистрация (константы и запись в registry):**

```rust
// crates/tool-runtime/src/tools/git_advanced.rs:552-559
/// Stable registry identifier for applying and removing a stash.
pub const STASH_POP_NAME: &str = "git_stash_pop";
/// User-facing description of applying and removing a stash.
pub const STASH_POP_DESCRIPTION: &str = "Apply a stash and remove it from the stash list";
/// Permission required to pop a stash.
pub const STASH_POP_PERMISSIONS: &[Permission] = &[Permission::GitWrite];
/// Maximum runtime for popping a stash.
pub const STASH_POP_TIMEOUT: Duration = Duration::from_secs(20);
```

```rust
// crates/tool-runtime/src/registry.rs:731-736
            (
                tools::git_advanced::STASH_POP_NAME,
                tools::git_advanced::STASH_POP_DESCRIPTION,
                tools::git_advanced::STASH_POP_PERMISSIONS,
                tools::git_advanced::STASH_POP_TIMEOUT,
            ),
```

**Схема аргументов:**

```rust
// crates/tool-runtime/src/manifest.rs:453-456
        "git_stash_pop" | "git_stash_apply" | "git_stash_drop" => object(
            serde_json::json!({"index":string("Optional stash index")}),
            &[],
        ),
```

```rust
// crates/tool-runtime/src/tools/git_advanced.rs:592-597
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct StashIndexInput {
    #[serde(default)]
    index: Option<String>,
}
```

**Валидация аргументов:**

```rust
// crates/tool-runtime/src/tools/git_advanced.rs:652
    let opts: StashIndexInput = parse_git_input(tool, input)?;
```

**Исполнение (делегирование в общий helper):**

```rust
// crates/tool-runtime/src/tools/git_advanced.rs:631-634
/// Applies a stash and removes it from the stash list.
pub async fn stash_pop(ctx: &ToolContext, input: Value) -> Result<ToolResult, ToolError> {
    stash_index_action(ctx, input, STASH_POP_NAME, "pop").await
}
```

```rust
// crates/tool-runtime/src/tools/git_advanced.rs:646-663
async fn stash_index_action(
    ctx: &ToolContext,
    input: Value,
    tool: &str,
    action: &str,
) -> Result<ToolResult, ToolError> {
    let opts: StashIndexInput = parse_git_input(tool, input)?;
    let mut command = Command::new("git");
    command.args(["stash", action]);
    if let Some(index) = &opts.index {
        command.arg(index);
    }
    let stdout = run_git_output(ctx, command, tool).await?;
    Ok(ToolResult {
        output: stdout,
        structured: json!({"index": opts.index}),
    })
}
```

**Ошибки и таймауты:** 20 с; конфликт при применении → git код ≠ 0 → `Execution` (stash при этом остаётся в списке — решает git).
**Sandbox / ограничения путей / whitelist:** `GitWrite`; `index` — свободная строка, передаётся отдельным аргументом (валидация формата `stash@{n}` отсутствует).
**ОС:** Windows / macOS / Linux.

---

#### `git_stash_apply`
**Файл:** `crates/tool-runtime/src/tools/git_advanced.rs:636-639`
**Что делает:** Применяет stash, оставляя его в списке (`git stash apply [<index>]`).
**Регистрация (константы и запись в registry):**

```rust
// crates/tool-runtime/src/tools/git_advanced.rs:561-568
/// Stable registry identifier for applying a stash without removing it.
pub const STASH_APPLY_NAME: &str = "git_stash_apply";
/// User-facing description of applying a stash.
pub const STASH_APPLY_DESCRIPTION: &str = "Apply a stash, keeping it in the stash list";
/// Permission required to apply a stash.
pub const STASH_APPLY_PERMISSIONS: &[Permission] = &[Permission::GitWrite];
/// Maximum runtime for applying a stash.
pub const STASH_APPLY_TIMEOUT: Duration = Duration::from_secs(20);
```

```rust
// crates/tool-runtime/src/registry.rs:737-742
            (
                tools::git_advanced::STASH_APPLY_NAME,
                tools::git_advanced::STASH_APPLY_DESCRIPTION,
                tools::git_advanced::STASH_APPLY_PERMISSIONS,
                tools::git_advanced::STASH_APPLY_TIMEOUT,
            ),
```

**Схема аргументов:**

```rust
// crates/tool-runtime/src/manifest.rs:453-456
        "git_stash_pop" | "git_stash_apply" | "git_stash_drop" => object(
            serde_json::json!({"index":string("Optional stash index")}),
            &[],
        ),
```

```rust
// crates/tool-runtime/src/tools/git_advanced.rs:592-597
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct StashIndexInput {
    #[serde(default)]
    index: Option<String>,
}
```

**Валидация аргументов:** тот же `stash_index_action` → `parse_git_input(tool, input)` (`git_advanced.rs:652`), других проверок нет.

**Исполнение:**

```rust
// crates/tool-runtime/src/tools/git_advanced.rs:636-639
/// Applies a stash while keeping it in the stash list.
pub async fn stash_apply(ctx: &ToolContext, input: Value) -> Result<ToolResult, ToolError> {
    stash_index_action(ctx, input, STASH_APPLY_NAME, "apply").await
}
```

**Ошибки и таймауты:** 20 с; конфликт → `Execution`; helper `stash_index_action` использует `run_git_output`, поэтому вывод и ошибки — в том же формате.
**Sandbox / ограничения путей / whitelist:** `GitWrite`; отличие от `pop` только в подкоманде.
**ОС:** Windows / macOS / Linux.

---

#### `git_stash_drop`
**Файл:** `crates/tool-runtime/src/tools/git_advanced.rs:641-644`
**Что делает:** Удаляет stash без применения (`git stash drop [<index>]`).
**Регистрация (константы и запись в registry):**

```rust
// crates/tool-runtime/src/tools/git_advanced.rs:570-577
/// Stable registry identifier for dropping a stash.
pub const STASH_DROP_NAME: &str = "git_stash_drop";
/// User-facing description of dropping a stash.
pub const STASH_DROP_DESCRIPTION: &str = "Drop a stash without applying it";
/// Permission required to drop a stash.
pub const STASH_DROP_PERMISSIONS: &[Permission] = &[Permission::GitWrite];
/// Maximum runtime for dropping a stash.
pub const STASH_DROP_TIMEOUT: Duration = Duration::from_secs(20);
```

```rust
// crates/tool-runtime/src/registry.rs:743-748
            (
                tools::git_advanced::STASH_DROP_NAME,
                tools::git_advanced::STASH_DROP_DESCRIPTION,
                tools::git_advanced::STASH_DROP_PERMISSIONS,
                tools::git_advanced::STASH_DROP_TIMEOUT,
            ),
```

**Схема аргументов:**

```rust
// crates/tool-runtime/src/manifest.rs:453-456
        "git_stash_pop" | "git_stash_apply" | "git_stash_drop" => object(
            serde_json::json!({"index":string("Optional stash index")}),
            &[],
        ),
```

```rust
// crates/tool-runtime/src/tools/git_advanced.rs:592-597
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct StashIndexInput {
    #[serde(default)]
    index: Option<String>,
}
```

**Валидация аргументов:** общий `stash_index_action` → `parse_git_input(tool, input)` (`git_advanced.rs:652`).

**Исполнение:**

```rust
// crates/tool-runtime/src/tools/git_advanced.rs:641-644
/// Drops a stash without applying it.
pub async fn stash_drop(ctx: &ToolContext, input: Value) -> Result<ToolResult, ToolError> {
    stash_index_action(ctx, input, STASH_DROP_NAME, "drop").await
}
```

**Ошибки и таймауты:** 20 с; несуществующий индекс → `Execution`; `structured.index` повторяет то, что передали (при `None` — `null`).
**Sandbox / ограничения путей / whitelist:** `GitWrite`; операция необратима (stash пропадает), поэтому в UI требуется approval по политике.
**ОС:** Windows / macOS / Linux.

---

#### `git_remote_list`
**Файл:** `crates/tool-runtime/src/tools/git_advanced.rs:713-725`
**Что делает:** Показывает remote'ы и их URL (`git remote -v`).
**Регистрация (константы и запись в registry):**

```rust
// crates/tool-runtime/src/tools/git_advanced.rs:669-676
/// Stable registry identifier for listing remotes.
pub const REMOTE_LIST_NAME: &str = "git_remote_list";
/// User-facing description of remote listing.
pub const REMOTE_LIST_DESCRIPTION: &str = "List configured git remotes and their URLs";
/// Permission required to list remotes.
pub const REMOTE_LIST_PERMISSIONS: &[Permission] = &[Permission::GitRead];
/// Maximum runtime for a remote listing.
pub const REMOTE_LIST_TIMEOUT: Duration = Duration::from_secs(15);
```

```rust
// crates/tool-runtime/src/registry.rs:749-754
            (
                tools::git_advanced::REMOTE_LIST_NAME,
                tools::git_advanced::REMOTE_LIST_DESCRIPTION,
                tools::git_advanced::REMOTE_LIST_PERMISSIONS,
                tools::git_advanced::REMOTE_LIST_TIMEOUT,
            ),
```

**Схема аргументов:**

```rust
// crates/tool-runtime/src/manifest.rs:457
        "git_remote_list" => object(serde_json::json!({}), &[]),
```

```rust
// crates/tool-runtime/src/tools/git_advanced.rs:696-698
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RemoteListInput {}
```

**Валидация аргументов:**

```rust
// crates/tool-runtime/src/tools/git_advanced.rs:715
    let _: RemoteListInput = parse_git_input(REMOTE_LIST_NAME, input)?;
```

**Исполнение:**

```rust
// crates/tool-runtime/src/tools/git_advanced.rs:713-725
/// Lists configured remotes with their fetch and push URLs.
pub async fn remote_list(ctx: &ToolContext, input: Value) -> Result<ToolResult, ToolError> {
    let _: RemoteListInput = parse_git_input(REMOTE_LIST_NAME, input)?;
    let mut command = Command::new("git");
    command.args(["remote", "-v"]);
    let stdout = run_git_output(ctx, command, REMOTE_LIST_NAME).await?;
    Ok(ToolResult {
        output: stdout.clone(),
        structured: json!({
            "remotes": stdout.lines().collect::<Vec<_>>()
        }),
    })
}
```

**Ошибки и таймауты:** 15 с; сеть не используется (только локальная конфигурация).
**Sandbox / ограничения путей / whitelist:** `GitRead`; аргументы не принимаются.
**ОС:** Windows / macOS / Linux.

---

#### `git_remote_add`
**Файл:** `crates/tool-runtime/src/tools/git_advanced.rs:727-740`
**Что делает:** Добавляет remote с указанным URL (`git remote add <name> <url>`).
**Регистрация (константы и запись в registry):**

```rust
// crates/tool-runtime/src/tools/git_advanced.rs:678-685
/// Stable registry identifier for adding a remote.
pub const REMOTE_ADD_NAME: &str = "git_remote_add";
/// User-facing description of adding a remote.
pub const REMOTE_ADD_DESCRIPTION: &str = "Add a named git remote with its URL";
/// Permission required to add a remote.
pub const REMOTE_ADD_PERMISSIONS: &[Permission] = &[Permission::GitWrite];
/// Maximum runtime for adding a remote.
pub const REMOTE_ADD_TIMEOUT: Duration = Duration::from_secs(15);
```

```rust
// crates/tool-runtime/src/registry.rs:755-760
            (
                tools::git_advanced::REMOTE_ADD_NAME,
                tools::git_advanced::REMOTE_ADD_DESCRIPTION,
                tools::git_advanced::REMOTE_ADD_PERMISSIONS,
                tools::git_advanced::REMOTE_ADD_TIMEOUT,
            ),
```

**Схема аргументов:**

```rust
// crates/tool-runtime/src/manifest.rs:458-461
        "git_remote_add" => object(
            serde_json::json!({"name":string("Remote name"),"url":string("Remote URL")}),
            &["name", "url"],
        ),
```

```rust
// crates/tool-runtime/src/tools/git_advanced.rs:700-705
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RemoteAddInput {
    name: String,
    url: String,
}
```

**Валидация аргументов:**

```rust
// crates/tool-runtime/src/tools/git_advanced.rs:729
    let opts: RemoteAddInput = parse_git_input(REMOTE_ADD_NAME, input)?;
```

Схемной проверки URL (https/ssh/git, allow-list хостов, запрет credentials) здесь **нет** —
этот файл не вызывает `validate_remote_url` из `git.rs`.

**Исполнение:**

```rust
// crates/tool-runtime/src/tools/git_advanced.rs:727-740
/// Adds a named remote.
pub async fn remote_add(ctx: &ToolContext, input: Value) -> Result<ToolResult, ToolError> {
    let opts: RemoteAddInput = parse_git_input(REMOTE_ADD_NAME, input)?;
    let mut command = Command::new("git");
    command
        .args(["remote", "add"])
        .arg(&opts.name)
        .arg(&opts.url);
    let stdout = run_git_output(ctx, command, REMOTE_ADD_NAME).await?;
    Ok(ToolResult {
        output: stdout,
        structured: json!({"remote": opts.name, "url": opts.url}),
    })
}
```

**Ошибки и таймауты:** 15 с; существующий remote → `Execution`; URL в `structured` возвращается как передан.
**Sandbox / ограничения путей / whitelist:** `GitWrite`; сеть не затрагивается (только запись в `.git/config`); главное ограничение — URL не проверяется, сравнить с `validate_remote_url` в `crates/tool-runtime/src/tools/git.rs:581-658`, который применяется только к `git_push`/`git_pull`.
**ОС:** Windows / macOS / Linux.

---

#### `git_remote_remove`
**Файл:** `crates/tool-runtime/src/tools/git_advanced.rs:742-752`
**Что делает:** Удаляет настроенный remote (`git remote remove <name>`).
**Регистрация (константы и запись в registry):**

```rust
// crates/tool-runtime/src/tools/git_advanced.rs:687-694
/// Stable registry identifier for removing a remote.
pub const REMOTE_REMOVE_NAME: &str = "git_remote_remove";
/// User-facing description of removing a remote.
pub const REMOTE_REMOVE_DESCRIPTION: &str = "Remove a configured git remote";
/// Permission required to remove a remote.
pub const REMOTE_REMOVE_PERMISSIONS: &[Permission] = &[Permission::GitWrite];
/// Maximum runtime for removing a remote.
pub const REMOTE_REMOVE_TIMEOUT: Duration = Duration::from_secs(15);
```

```rust
// crates/tool-runtime/src/registry.rs:761-766
            (
                tools::git_advanced::REMOTE_REMOVE_NAME,
                tools::git_advanced::REMOTE_REMOVE_DESCRIPTION,
                tools::git_advanced::REMOTE_REMOVE_PERMISSIONS,
                tools::git_advanced::REMOTE_REMOVE_TIMEOUT,
            ),
```

**Схема аргументов:**

```rust
// crates/tool-runtime/src/manifest.rs:462
        "git_remote_remove" => object(serde_json::json!({"name":string("Remote name")}), &["name"]),
```

```rust
// crates/tool-runtime/src/tools/git_advanced.rs:707-711
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RemoteNameInput {
    name: String,
}
```

**Валидация аргументов:**

```rust
// crates/tool-runtime/src/tools/git_advanced.rs:744
    let opts: RemoteNameInput = parse_git_input(REMOTE_REMOVE_NAME, input)?;
```

**Исполнение:**

```rust
// crates/tool-runtime/src/tools/git_advanced.rs:742-752
/// Removes a configured remote.
pub async fn remote_remove(ctx: &ToolContext, input: Value) -> Result<ToolResult, ToolError> {
    let opts: RemoteNameInput = parse_git_input(REMOTE_REMOVE_NAME, input)?;
    let mut command = Command::new("git");
    command.args(["remote", "remove"]).arg(&opts.name);
    let stdout = run_git_output(ctx, command, REMOTE_REMOVE_NAME).await?;
    Ok(ToolResult {
        output: stdout,
        structured: json!({"remote": opts.name}),
    })
}
```

**Ошибки и таймауты:** 15 с; неизвестный remote → `Execution`; удаление локальных remote-tracking ссылок выполняет сам git.
**Sandbox / ограничения путей / whitelist:** `GitWrite`; имя remote не валидируется (в отличие от `validate_configured_remote` в `git.rs:558-579`, который используется для push/pull).
**ОС:** Windows / macOS / Linux.

---

### 6.2 Worktree: Core-owned рабочие копии

Модуль `crates/tool-runtime/src/tools/git_worktree.rs` — отдельная граница: путь worktree
не приходит от модели, а собирается из `ctx.workspace_root/.evohime/worktrees/<worktree_id>`,
и `worktree_id`/`base_commit` проходят `safe_token`. Права — `FilesystemRead`/`FilesystemWrite`,
а не `GitWrite`.

#### `git_worktree_create`
**Файл:** `crates/tool-runtime/src/tools/git_worktree.rs:38-91`
**Что делает:** Создаёт detached-worktree в `.evohime/worktrees/<worktree_id>` от `base_commit`
и возвращает `root_ref`, `detached: true`, `status: "ready"`.
**Регистрация (константы и запись в registry):**

```rust
// crates/tool-runtime/src/tools/git_worktree.rs:9-12
pub const CREATE_NAME: &str = "git_worktree_create";
pub const CREATE_DESCRIPTION: &str = "Create a Core-owned detached Git worktree for one task";
pub const CREATE_PERMISSIONS: &[Permission] = &[Permission::FilesystemWrite];
pub const CREATE_TIMEOUT: Duration = Duration::from_secs(30);
```

```rust
// crates/tool-runtime/src/registry.rs:783-788
        registry.register(ToolDefinition {
            name: tools::git_worktree::CREATE_NAME,
            description: tools::git_worktree::CREATE_DESCRIPTION,
            permissions: tools::git_worktree::CREATE_PERMISSIONS,
            timeout: tools::git_worktree::CREATE_TIMEOUT,
        });
```

**Схема аргументов:**

```rust
// crates/tool-runtime/src/manifest.rs:214-217
        "git_worktree_create" => object(
            serde_json::json!({"worktree_id":string("Core-generated task worktree identity"),"base_commit":string("Validated Git commit/ref")}),
            &["worktree_id", "base_commit"],
        ),
```

```rust
// crates/tool-runtime/src/tools/git_worktree.rs:23-27
#[derive(Debug, Deserialize)]
struct CreateInput {
    worktree_id: String,
    base_commit: String,
}
```

**Валидация аргументов:**

```rust
// crates/tool-runtime/src/tools/git_worktree.rs:29-49
fn safe_token(value: &str, max: usize) -> bool {
    !value.is_empty()
        && value.len() <= max
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'/'))
        && !value.starts_with('-')
}

pub async fn create(ctx: &ToolContext, input: Value) -> Result<ToolResult, ToolError> {
    let input: CreateInput =
        serde_json::from_value(input).map_err(|e| ToolError::InvalidInput {
            tool: CREATE_NAME.into(),
            message: e.to_string(),
        })?;
    if !safe_token(&input.worktree_id, 128) || !safe_token(&input.base_commit, 128) {
        return Err(ToolError::InvalidInput {
            tool: CREATE_NAME.into(),
            message: "worktree id and base commit must be bounded safe tokens".into(),
        });
    }
```

Дополнительно проверяется, что путь ещё не занят (см. ниже).

**Исполнение:**

```rust
// crates/tool-runtime/src/tools/git_worktree.rs:50-91
    let root = ctx
        .workspace_root
        .join(".evohime")
        .join("worktrees")
        .join(&input.worktree_id);
    if root.exists() {
        return Err(ToolError::Execution(
            "worktree destination already exists".into(),
        ));
    }
    let parent = root.parent().ok_or_else(|| ToolError::InvalidInput {
        tool: "git_worktree".into(),
        message: "worktree path has no parent".into(),
    })?;
    tokio::fs::create_dir_all(parent)
        .await
        .map_err(|e| ToolError::Execution(e.to_string()))?;
    let mut command = Command::new("git");
    command
        .arg("-C")
        .arg(&ctx.workspace_root)
        .arg("worktree")
        .arg("add")
        .arg("--detach")
        .arg(&root)
        .arg(&input.base_commit);
    let output = run_bounded_git(&mut command)
        .await
        .map_err(|e| ToolError::Execution(format!("git worktree unavailable: {e}")))?;
    if !output.status.success() {
        return Err(ToolError::Execution(
            String::from_utf8_lossy(&output.stderr)
                .chars()
                .take(2000)
                .collect(),
        ));
    }
    Ok(ToolResult {
        output: format!("created detached worktree {}", input.worktree_id),
        structured: json!({"worktree_id": input.worktree_id, "root_ref": format!(".evohime/worktrees/{}", input.worktree_id), "base_commit": input.base_commit, "detached": true, "status": "ready"}),
    })
}
```

**Ошибки и таймауты:** 30 с; занятый путь → `Execution("worktree destination already exists")`; git недоступен → `Execution("git worktree unavailable: …")`; stderr обрезается до 2000 символов.
**Sandbox / ограничения путей / whitelist:** путь жёстко Core-owned (`.evohime/worktrees/<id>` внутри workspace), внешний путь подставить нельзя; `safe_token` разрешает только ASCII-алфанумерику, `-`, `_`, `/`, запрещает ведущий `-`, длину > 128 и (важно) точку, поэтому `..` невозможен; `--detach` фиксирован, ветки не создаются.
**ОС:** Windows / macOS / Linux (нужен `git worktree`, git ≥ 2.5).

---

#### `git_worktree_remove`
**Файл:** `crates/tool-runtime/src/tools/git_worktree.rs:98-156`
**Что делает:** Удаляет Core-owned worktree только если `git status --porcelain` пуст; грязный worktree блокируется.
**Регистрация (константы и запись в registry):**

```rust
// crates/tool-runtime/src/tools/git_worktree.rs:13-16
pub const REMOVE_NAME: &str = "git_worktree_remove";
pub const REMOVE_DESCRIPTION: &str = "Remove a clean Core-owned detached task worktree";
pub const REMOVE_PERMISSIONS: &[Permission] = &[Permission::FilesystemWrite];
pub const REMOVE_TIMEOUT: Duration = Duration::from_secs(30);
```

```rust
// crates/tool-runtime/src/registry.rs:789-794
        registry.register(ToolDefinition {
            name: tools::git_worktree::REMOVE_NAME,
            description: tools::git_worktree::REMOVE_DESCRIPTION,
            permissions: tools::git_worktree::REMOVE_PERMISSIONS,
            timeout: tools::git_worktree::REMOVE_TIMEOUT,
        });
```

**Схема аргументов:**

```rust
// crates/tool-runtime/src/manifest.rs:218-221
        "git_worktree_remove" => object(
            serde_json::json!({"worktree_id":string("Core-generated task worktree identity")}),
            &["worktree_id"],
        ),
```

```rust
// crates/tool-runtime/src/tools/git_worktree.rs:93-96
#[derive(Debug, Deserialize)]
struct RemoveInput {
    worktree_id: String,
}
```

**Валидация аргументов:**

```rust
// crates/tool-runtime/src/tools/git_worktree.rs:104-109
    if !safe_token(&input.worktree_id, 128) {
        return Err(ToolError::InvalidInput {
            tool: REMOVE_NAME.into(),
            message: "invalid worktree id".into(),
        });
    }
```

(`safe_token` — тот же, что выше, `git_worktree.rs:29-36`.)

**Исполнение:**

```rust
// crates/tool-runtime/src/tools/git_worktree.rs:110-156
    let root = ctx
        .workspace_root
        .join(".evohime")
        .join("worktrees")
        .join(&input.worktree_id);
    let mut status_command = Command::new("git");
    status_command
        .arg("-C")
        .arg(&root)
        .arg("status")
        .arg("--porcelain");
    let status = run_bounded_git(&mut status_command)
        .await
        .map_err(|e| ToolError::Execution(e.to_string()))?;
    if !status.status.success() {
        return Err(ToolError::Execution(
            "worktree status is unavailable; cleanup is blocked".into(),
        ));
    }
    if !status.stdout.is_empty() {
        return Err(ToolError::Execution(
            "unintegrated changes prevent cleanup".into(),
        ));
    }
    let mut command = Command::new("git");
    command
        .arg("-C")
        .arg(&ctx.workspace_root)
        .arg("worktree")
        .arg("remove")
        .arg(&root);
    let output = run_bounded_git(&mut command)
        .await
        .map_err(|e| ToolError::Execution(e.to_string()))?;
    if !output.status.success() {
        return Err(ToolError::Execution(
            String::from_utf8_lossy(&output.stderr)
                .chars()
                .take(2000)
                .collect(),
        ));
    }
    Ok(ToolResult {
        output: format!("removed clean worktree {}", input.worktree_id),
        structured: json!({"worktree_id": input.worktree_id, "status": "removed", "unintegrated_changes": false}),
    })
}
```

**Ошибки и таймауты:** 30 с; три отказа: `worktree status is unavailable; cleanup is blocked`, `unintegrated changes prevent cleanup`, stderr git (до 2000 символов). `--force` не используется.
**Sandbox / ограничения путей / whitelist:** удаляется только `.evohime/worktrees/<id>`; внешний путь невозможен; worktree с любыми изменениями (включая untracked) не удаляется.
**ОС:** Windows / macOS / Linux.

---

#### `git_worktree_preflight`
**Файл:** `crates/tool-runtime/src/tools/git_worktree.rs:164-224`
**Что делает:** Ничего не меняет: сравнивает `HEAD` worktree с `base_commit` и смотрит `status --porcelain`; в `structured.integration` отдаёт `ready` или `conflict`.
**Регистрация (константы и запись в registry):**

```rust
// crates/tool-runtime/src/tools/git_worktree.rs:17-21
pub const PREFLIGHT_NAME: &str = "git_worktree_preflight";
pub const PREFLIGHT_DESCRIPTION: &str =
    "Inspect a task worktree for safe integration without applying changes";
pub const PREFLIGHT_PERMISSIONS: &[Permission] = &[Permission::FilesystemRead];
pub const PREFLIGHT_TIMEOUT: Duration = Duration::from_secs(10);
```

```rust
// crates/tool-runtime/src/registry.rs:795-800
        registry.register(ToolDefinition {
            name: tools::git_worktree::PREFLIGHT_NAME,
            description: tools::git_worktree::PREFLIGHT_DESCRIPTION,
            permissions: tools::git_worktree::PREFLIGHT_PERMISSIONS,
            timeout: tools::git_worktree::PREFLIGHT_TIMEOUT,
        });
```

**Схема аргументов:**

```rust
// crates/tool-runtime/src/manifest.rs:222-225
        "git_worktree_preflight" => object(
            serde_json::json!({"worktree_id":string("Core-generated task worktree identity"),"base_commit":string("Pinned base commit")}),
            &["worktree_id", "base_commit"],
        ),
```

```rust
// crates/tool-runtime/src/tools/git_worktree.rs:158-162
#[derive(Debug, Deserialize)]
struct PreflightInput {
    worktree_id: String,
    base_commit: String,
}
```

**Валидация аргументов:**

```rust
// crates/tool-runtime/src/tools/git_worktree.rs:170-175
    if !safe_token(&input.worktree_id, 128) || !safe_token(&input.base_commit, 128) {
        return Err(ToolError::InvalidInput {
            tool: PREFLIGHT_NAME.into(),
            message: "invalid worktree or base token".into(),
        });
    }
```

**Исполнение:**

```rust
// crates/tool-runtime/src/tools/git_worktree.rs:176-224
    let root = ctx
        .workspace_root
        .join(".evohime")
        .join("worktrees")
        .join(&input.worktree_id);
    let mut head_command = Command::new("git");
    head_command
        .arg("-C")
        .arg(&root)
        .arg("rev-parse")
        .arg("HEAD");
    let head = run_bounded_git(&mut head_command)
        .await
        .map_err(|e| ToolError::Execution(e.to_string()))?;
    let mut base_command = Command::new("git");
    base_command
        .arg("-C")
        .arg(&root)
        .arg("rev-parse")
        .arg(&input.base_commit);
    let base = run_bounded_git(&mut base_command)
        .await
        .map_err(|e| ToolError::Execution(e.to_string()))?;
    let mut status_command = Command::new("git");
    status_command
        .arg("-C")
        .arg(&root)
        .arg("status")
        .arg("--porcelain");
    let status = run_bounded_git(&mut status_command)
        .await
        .map_err(|e| ToolError::Execution(e.to_string()))?;
    if !head.status.success() || !base.status.success() || !status.status.success() {
        return Err(ToolError::Execution(
            "worktree preflight unavailable".into(),
        ));
    }
    let current = String::from_utf8_lossy(&head.stdout).trim().to_owned();
    let resolved_base = String::from_utf8_lossy(&base.stdout).trim().to_owned();
    let dirty = !status.stdout.is_empty();
    let base_match = current == resolved_base;
    Ok(ToolResult {
        output: format!(
            "worktree preflight: dirty={dirty}, base_match={}",
            base_match
        ),
        structured: json!({"worktree_id": input.worktree_id, "current_head": current, "base_commit": resolved_base, "base_match": base_match, "dirty": dirty, "integration": if dirty || !base_match { "conflict" } else { "ready" }}),
    })
}
```

**Ошибки и таймауты:** 10 с; любая из трёх команд с кодом ≠ 0 → `Execution("worktree preflight unavailable")`; права только на чтение.
**Sandbox / ограничения путей / whitelist:** работает исключительно с `.evohime/worktrees/<id>`; `base_commit` ограничен `safe_token`; никаких записей в дерево.
**ОС:** Windows / macOS / Linux.

---

### 6.3 Cargo

Все пять инструментов — один файл и один общий ограниченный запуск процесса: 1 МиБ на поток,
`stdin = null`, `kill_on_drop`, Job Object на Windows. Таймаут дополнительно применяется
обёрткой реестра (см. 6.1).

**Файл:** `crates/tool-runtime/src/tools/cargo.rs:357-410` (helper один раз)

```rust
struct BoundedCommandOutput {
    status: ExitStatus,
    stdout: Vec<u8>,
    stderr: Vec<u8>,
}

async fn run_bounded_command(command: &mut Command) -> std::io::Result<BoundedCommandOutput> {
    command
        .kill_on_drop(true)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = command.spawn()?;
    let _process_guard =
        crate::execution_policy_profiles::ProcessGuard::attach_process_tree(&mut child)?;
    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| std::io::Error::other("cargo stdout unavailable"))?;
    let stderr = child
        .stderr
        .take()
        .ok_or_else(|| std::io::Error::other("cargo stderr unavailable"))?;
    let mut stdout_reader = tokio::io::BufReader::new(stdout);
    let mut stderr_reader = tokio::io::BufReader::new(stderr);
    let stdout = read_bounded(&mut stdout_reader);
    let stderr = read_bounded(&mut stderr_reader);
    let status = child.wait();
    let (stdout, stderr, status) = tokio::join!(stdout, stderr, status);
    Ok(BoundedCommandOutput {
        status: status?,
        stdout: stdout?,
        stderr: stderr?,
    })
}

async fn read_bounded<R: tokio::io::AsyncRead + Unpin>(reader: &mut R) -> std::io::Result<Vec<u8>> {
    let mut output = Vec::with_capacity(MAX_CARGO_OUTPUT_BYTES.min(16 * 1024));
    let mut chunk = [0_u8; 16 * 1024];
    loop {
        let read = reader.read(&mut chunk).await?;
        if read == 0 {
            break;
        }
        if output.len() <= MAX_CARGO_OUTPUT_BYTES {
            output.extend_from_slice(&chunk[..read.min(MAX_CARGO_OUTPUT_BYTES + 1 - output.len())]);
        }
    }
    Ok(output)
}

fn bounded_text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(&bytes[..bytes.len().min(MAX_CARGO_OUTPUT_BYTES)]).to_string()
}
```

#### `cargo_build`
**Файл:** `crates/tool-runtime/src/tools/cargo.rs:40-84`
**Что делает:** `cargo build` с опциями `--release`, `-p <package>`, `--features <features>`; ненулевой код — ошибка инструмента.
**Регистрация (константы и запись в registry):**

```rust
// crates/tool-runtime/src/tools/cargo.rs:16-24
/// Registry identifier for the Cargo build action.
pub const BUILD_NAME: &str = "cargo_build";
/// Human-readable description shown for the Cargo build action.
pub const BUILD_DESCRIPTION: &str =
    "Build Rust project (cargo build). Use instead of bash with 'cargo build'.";
/// Permission required before invoking Cargo build.
pub const BUILD_PERMISSIONS: &[Permission] = &[Permission::ShellExecute];
/// Maximum time allowed for a Cargo build invocation.
pub const BUILD_TIMEOUT: Duration = Duration::from_secs(300);
```

```rust
// crates/tool-runtime/src/registry.rs:841-846
        registry.register(ToolDefinition {
            name: tools::cargo::BUILD_NAME,
            description: tools::cargo::BUILD_DESCRIPTION,
            permissions: tools::cargo::BUILD_PERMISSIONS,
            timeout: tools::cargo::BUILD_TIMEOUT,
        });
```

**Схема аргументов:**

```rust
// crates/tool-runtime/src/manifest.rs:534-537
        "cargo_build" => object(
            serde_json::json!({"release":{"type":"boolean"},"package":string("Optional package"),"features":string("Optional comma-separated features")}),
            &[],
        ),
```

```rust
// crates/tool-runtime/src/tools/cargo.rs:26-34
#[derive(Debug, Deserialize)]
struct BuildInput {
    #[serde(default)]
    release: bool,
    #[serde(default)]
    package: Option<String>,
    #[serde(default)]
    features: Option<String>,
}
```

**Валидация аргументов:**

```rust
// crates/tool-runtime/src/tools/cargo.rs:41-44
    let opts: BuildInput = serde_json::from_value(input).map_err(|e| ToolError::InvalidInput {
        tool: BUILD_NAME.to_string(),
        message: e.to_string(),
    })?;
```

Значения полей не проверяются и не санитизируются.

**Исполнение:**

```rust
// crates/tool-runtime/src/tools/cargo.rs:36-84
/// Runs `cargo build` in the task workspace with optional release, package, and feature flags.
///
/// Returns bounded stdout on success and a [`ToolError::Execution`] containing bounded stderr
/// when Cargo exits unsuccessfully.
pub async fn build(ctx: &ToolContext, input: Value) -> Result<ToolResult, ToolError> {
    let opts: BuildInput = serde_json::from_value(input).map_err(|e| ToolError::InvalidInput {
        tool: BUILD_NAME.to_string(),
        message: e.to_string(),
    })?;

    let mut cmd = Command::new("cargo");
    cmd.arg("build");

    if opts.release {
        cmd.arg("--release");
    }

    if let Some(pkg) = opts.package {
        cmd.arg("-p").arg(pkg);
    }

    if let Some(features) = opts.features {
        cmd.arg("--features").arg(features);
    }

    cmd.current_dir(&ctx.workspace_root);
    let output = run_bounded_command(&mut cmd)
        .await
        .map_err(|e| ToolError::Execution(format!("cargo build failed: {e}")))?;

    let stdout = bounded_text(&output.stdout);
    let stderr = bounded_text(&output.stderr);

    if !output.status.success() {
        return Err(ToolError::Execution(format!(
            "cargo build failed:\n{}",
            stderr
        )));
    }

    Ok(ToolResult {
        output: stdout.clone(),
        structured: json!({
            "action": "build",
            "release": opts.release,
            "success": true
        }),
    })
}
```

**Ошибки и таймауты:** 300 с на инструмент; провал сборки → `Execution("cargo build failed:\n<stderr>")`; вывод каждого потока обрезается до 1 МиБ; потомки убиваются при таймауте/отмене (Job Object).
**Sandbox / ограничения путей / whitelist:** `ShellExecute`; `cwd` — всегда `ctx.workspace_root`, произвольную директорию задать нельзя; подкоманда зашита (`build`), флаги фиксированы; окружение не подменяется (нет `apply_environment`), наследуется от Core.
**ОС:** Windows / macOS / Linux (нужен `cargo` в PATH).

---

#### `cargo_test`
**Файл:** `crates/tool-runtime/src/tools/cargo.rs:116-164`
**Что делает:** `cargo test` с `-p`, `--lib`, `--doc` и фильтром имени; провал тестов **не** ошибка инструмента — он возвращается в `structured.success`.
**Регистрация (константы и запись в registry):**

```rust
// crates/tool-runtime/src/tools/cargo.rs:90-98
/// Registry identifier for the Cargo test action.
pub const TEST_NAME: &str = "cargo_test";
/// Human-readable description shown for the Cargo test action.
pub const TEST_DESCRIPTION: &str =
    "Run Rust tests (cargo test). Use instead of bash with 'cargo test'.";
/// Permission required before invoking Cargo test.
pub const TEST_PERMISSIONS: &[Permission] = &[Permission::ShellExecute];
/// Maximum time allowed for a Cargo test invocation.
pub const TEST_TIMEOUT: Duration = Duration::from_secs(300);
```

```rust
// crates/tool-runtime/src/registry.rs:847-852
        registry.register(ToolDefinition {
            name: tools::cargo::TEST_NAME,
            description: tools::cargo::TEST_DESCRIPTION,
            permissions: tools::cargo::TEST_PERMISSIONS,
            timeout: tools::cargo::TEST_TIMEOUT,
        });
```

**Схема аргументов:**

```rust
// crates/tool-runtime/src/manifest.rs:538-541
        "cargo_test" => object(
            serde_json::json!({"test_name":string("Optional test filter"),"package":string("Optional package"),"lib":{"type":"boolean"},"doc":{"type":"boolean"}}),
            &[],
        ),
```

```rust
// crates/tool-runtime/src/tools/cargo.rs:100-110
#[derive(Debug, Deserialize)]
struct TestInput {
    #[serde(default)]
    test_name: Option<String>,
    #[serde(default)]
    package: Option<String>,
    #[serde(default)]
    lib: bool,
    #[serde(default)]
    doc: bool,
}
```

**Валидация аргументов:**

```rust
// crates/tool-runtime/src/tools/cargo.rs:117-120
    let opts: TestInput = serde_json::from_value(input).map_err(|e| ToolError::InvalidInput {
        tool: TEST_NAME.to_string(),
        message: e.to_string(),
    })?;
```

**Исполнение:**

```rust
// crates/tool-runtime/src/tools/cargo.rs:112-164
/// Runs `cargo test` in the task workspace with optional package, target, doc, and test filters.
///
/// A non-zero Cargo exit status is represented in the returned result's `success` field and
/// captured output rather than as a tool execution error.
pub async fn test(ctx: &ToolContext, input: Value) -> Result<ToolResult, ToolError> {
    let opts: TestInput = serde_json::from_value(input).map_err(|e| ToolError::InvalidInput {
        tool: TEST_NAME.to_string(),
        message: e.to_string(),
    })?;

    let mut cmd = Command::new("cargo");
    cmd.arg("test");

    if let Some(pkg) = opts.package {
        cmd.arg("-p").arg(pkg);
    }

    if opts.lib {
        cmd.arg("--lib");
    }

    if opts.doc {
        cmd.arg("--doc");
    }

    if let Some(test) = opts.test_name {
        cmd.arg(test);
    }

    cmd.current_dir(&ctx.workspace_root);
    let output = run_bounded_command(&mut cmd)
        .await
        .map_err(|e| ToolError::Execution(format!("cargo test failed: {e}")))?;

    let stdout = bounded_text(&output.stdout);
    let stderr = bounded_text(&output.stderr);

    let success = output.status.success();

    Ok(ToolResult {
        output: if success {
            stdout.clone()
        } else {
            stderr.clone()
        },
        structured: json!({
            "action": "test",
            "success": success,
            "stdout": stdout,
            "stderr": stderr
        }),
    })
}
```

**Ошибки и таймауты:** 300 с; ошибка запуска процесса → `Execution`; упавшие тесты → обычный результат с `success: false` и обрезанными stdout/stderr (по 1 МиБ).
**Sandbox / ограничения путей / whitelist:** `ShellExecute`; `cwd` фиксирован; подкоманда `test`; аргументы — только перечисленные флаги плюс один фильтр (передаётся отдельным аргументом, без оболочки).
**ОС:** Windows / macOS / Linux.

---

#### `cargo_fmt`
**Файл:** `crates/tool-runtime/src/tools/cargo.rs:189-228`
**Что делает:** `cargo fmt` или `cargo fmt --check`; в режиме проверки расхождения форматирования — ошибка.
**Регистрация (константы и запись в registry):**

```rust
// crates/tool-runtime/src/tools/cargo.rs:170-178
/// Registry identifier for the Cargo formatting action.
pub const FMT_NAME: &str = "cargo_fmt";
/// Human-readable description shown for the Cargo formatting action.
pub const FMT_DESCRIPTION: &str =
    "Format Rust code (cargo fmt). Use instead of bash with 'cargo fmt'.";
/// Permission required because formatting may write workspace files.
pub const FMT_PERMISSIONS: &[Permission] = &[Permission::FilesystemWrite];
/// Maximum time allowed for a formatting invocation.
pub const FMT_TIMEOUT: Duration = Duration::from_secs(60);
```

```rust
// crates/tool-runtime/src/registry.rs:853-858
        registry.register(ToolDefinition {
            name: tools::cargo::FMT_NAME,
            description: tools::cargo::FMT_DESCRIPTION,
            permissions: tools::cargo::FMT_PERMISSIONS,
            timeout: tools::cargo::FMT_TIMEOUT,
        });
```

**Схема аргументов:**

```rust
// crates/tool-runtime/src/manifest.rs:542
        "cargo_fmt" => object(serde_json::json!({"check":{"type":"boolean"}}), &[]),
```

```rust
// crates/tool-runtime/src/tools/cargo.rs:180-184
#[derive(Debug, Deserialize)]
struct FmtInput {
    #[serde(default)]
    check: bool,
}
```

**Валидация аргументов:**

```rust
// crates/tool-runtime/src/tools/cargo.rs:190-193
    let opts: FmtInput = serde_json::from_value(input).map_err(|e| ToolError::InvalidInput {
        tool: FMT_NAME.to_string(),
        message: e.to_string(),
    })?;
```

**Исполнение:**

```rust
// crates/tool-runtime/src/tools/cargo.rs:186-228
/// Runs `cargo fmt` in the task workspace, optionally checking without modifying files.
///
/// In check mode, formatting differences are returned as [`ToolError::Execution`].
pub async fn fmt(ctx: &ToolContext, input: Value) -> Result<ToolResult, ToolError> {
    let opts: FmtInput = serde_json::from_value(input).map_err(|e| ToolError::InvalidInput {
        tool: FMT_NAME.to_string(),
        message: e.to_string(),
    })?;

    let mut cmd = Command::new("cargo");
    cmd.arg("fmt");

    if opts.check {
        cmd.arg("--check");
    }

    cmd.current_dir(&ctx.workspace_root);
    let output = run_bounded_command(&mut cmd)
        .await
        .map_err(|e| ToolError::Execution(format!("cargo fmt failed: {e}")))?;

    let stderr = bounded_text(&output.stderr);

    if !output.status.success() && opts.check {
        return Err(ToolError::Execution(format!(
            "Code formatting issues found:\n{}",
            stderr
        )));
    }

    Ok(ToolResult {
        output: if opts.check {
            "Code is properly formatted".to_string()
        } else {
            "Code formatted".to_string()
        },
        structured: json!({
            "action": "fmt",
            "check": opts.check,
            "success": output.status.success()
        }),
    })
}
```

**Ошибки и таймауты:** 60 с; в `check`-режиме проблемы форматирования → `Execution("Code formatting issues found:…")`; в обычном режиме ненулевой код **не** превращается в ошибку — возвращается `structured.success: false` с текстом «Code formatted».
**Sandbox / ограничения путей / whitelist:** право `FilesystemWrite`, потому что форматирование переписывает файлы; `cwd` фиксирован на workspace; единственный флаг — `--check`.
**ОС:** Windows / macOS / Linux (нужен `rustfmt`/`cargo-fmt`).

---

#### `cargo_clippy`
**Файл:** `crates/tool-runtime/src/tools/cargo.rs:253-295`
**Что делает:** `cargo clippy [--all-targets] -- -D warnings`; любое предупреждение — ошибка.
**Регистрация (константы и запись в registry):**

```rust
// crates/tool-runtime/src/tools/cargo.rs:234-242
/// Registry identifier for the Clippy action.
pub const CLIPPY_NAME: &str = "cargo_clippy";
/// Human-readable description shown for the Clippy action.
pub const CLIPPY_DESCRIPTION: &str =
    "Run Rust linter (cargo clippy). Use instead of bash with 'cargo clippy'.";
/// Permission required before invoking Clippy.
pub const CLIPPY_PERMISSIONS: &[Permission] = &[Permission::ShellExecute];
/// Maximum time allowed for a Clippy invocation.
pub const CLIPPY_TIMEOUT: Duration = Duration::from_secs(120);
```

```rust
// crates/tool-runtime/src/registry.rs:859-864
        registry.register(ToolDefinition {
            name: tools::cargo::CLIPPY_NAME,
            description: tools::cargo::CLIPPY_DESCRIPTION,
            permissions: tools::cargo::CLIPPY_PERMISSIONS,
            timeout: tools::cargo::CLIPPY_TIMEOUT,
        });
```

**Схема аргументов:**

```rust
// crates/tool-runtime/src/manifest.rs:543-546
        "cargo_clippy" => object(
            serde_json::json!({"package":string("Optional package"),"all_targets":{"type":"boolean"}}),
            &[],
        ),
```

```rust
// crates/tool-runtime/src/tools/cargo.rs:244-250
#[derive(Debug, Deserialize)]
struct ClippyInput {
    #[serde(default)]
    package: Option<String>,
    #[serde(default)]
    all_targets: bool,
}
```

**Валидация аргументов:**

```rust
// crates/tool-runtime/src/tools/cargo.rs:254-257
    let opts: ClippyInput = serde_json::from_value(input).map_err(|e| ToolError::InvalidInput {
        tool: CLIPPY_NAME.to_string(),
        message: e.to_string(),
    })?;
```

**Исполнение:**

```rust
// crates/tool-runtime/src/tools/cargo.rs:252-295
/// Runs Clippy in the task workspace and treats lint failures as tool execution errors.
pub async fn clippy(ctx: &ToolContext, input: Value) -> Result<ToolResult, ToolError> {
    let opts: ClippyInput = serde_json::from_value(input).map_err(|e| ToolError::InvalidInput {
        tool: CLIPPY_NAME.to_string(),
        message: e.to_string(),
    })?;

    let mut cmd = Command::new("cargo");
    cmd.arg("clippy");

    if let Some(pkg) = opts.package {
        cmd.arg("-p").arg(pkg);
    }

    if opts.all_targets {
        cmd.arg("--all-targets");
    }

    cmd.arg("--");
    cmd.arg("-D").arg("warnings");

    cmd.current_dir(&ctx.workspace_root);
    let output = run_bounded_command(&mut cmd)
        .await
        .map_err(|e| ToolError::Execution(format!("cargo clippy failed: {e}")))?;

    let stdout = bounded_text(&output.stdout);
    let stderr = bounded_text(&output.stderr);

    if !output.status.success() {
        return Err(ToolError::Execution(format!(
            "clippy linting found issues:\n{}",
            stderr
        )));
    }

    Ok(ToolResult {
        output: stdout.clone(),
        structured: json!({
            "action": "clippy",
            "success": true
        }),
    })
}
```

**Ошибки и таймауты:** 120 с; предупреждение ломает сборку (`-D warnings`) → `Execution("clippy linting found issues:…")`; вывод каждого потока ≤ 1 МиБ.
**Sandbox / ограничения путей / whitelist:** `ShellExecute`; `--` и `-D warnings` добавляются всегда, модель не может их убрать; `cwd` фиксирован.
**ОС:** Windows / macOS / Linux (нужен `cargo-clippy`).

---

#### `cargo_check`
**Файл:** `crates/tool-runtime/src/tools/cargo.rs:320-355`
**Что делает:** `cargo check [-p <package>]` — проверка типов без линковки.
**Регистрация (константы и запись в registry):**

```rust
// crates/tool-runtime/src/tools/cargo.rs:301-309
/// Registry identifier for the Cargo check action.
pub const CHECK_NAME: &str = "cargo_check";
/// Human-readable description shown for the Cargo check action.
pub const CHECK_DESCRIPTION: &str =
    "Type-check Rust code without building (cargo check). Use instead of bash with 'cargo check'.";
/// Permission required before invoking Cargo check.
pub const CHECK_PERMISSIONS: &[Permission] = &[Permission::ShellExecute];
/// Maximum time allowed for a Cargo check invocation.
pub const CHECK_TIMEOUT: Duration = Duration::from_secs(120);
```

```rust
// crates/tool-runtime/src/registry.rs:865-870
        registry.register(ToolDefinition {
            name: tools::cargo::CHECK_NAME,
            description: tools::cargo::CHECK_DESCRIPTION,
            permissions: tools::cargo::CHECK_PERMISSIONS,
            timeout: tools::cargo::CHECK_TIMEOUT,
        });
```

**Схема аргументов:**

```rust
// crates/tool-runtime/src/manifest.rs:547-550
        "cargo_check" => object(
            serde_json::json!({"package":string("Optional package")}),
            &[],
        ),
```

```rust
// crates/tool-runtime/src/tools/cargo.rs:311-315
#[derive(Debug, Deserialize)]
struct CheckInput {
    #[serde(default)]
    package: Option<String>,
}
```

**Валидация аргументов:**

```rust
// crates/tool-runtime/src/tools/cargo.rs:321-324
    let opts: CheckInput = serde_json::from_value(input).map_err(|e| ToolError::InvalidInput {
        tool: CHECK_NAME.to_string(),
        message: e.to_string(),
    })?;
```

**Исполнение:**

```rust
// crates/tool-runtime/src/tools/cargo.rs:317-355
/// Runs `cargo check` in the task workspace, optionally limited to one package.
///
/// Returns bounded compiler output on success and a tool execution error on a non-zero exit.
pub async fn check(ctx: &ToolContext, input: Value) -> Result<ToolResult, ToolError> {
    let opts: CheckInput = serde_json::from_value(input).map_err(|e| ToolError::InvalidInput {
        tool: CHECK_NAME.to_string(),
        message: e.to_string(),
    })?;

    let mut cmd = Command::new("cargo");
    cmd.arg("check");

    if let Some(pkg) = opts.package {
        cmd.arg("-p").arg(pkg);
    }

    cmd.current_dir(&ctx.workspace_root);
    let output = run_bounded_command(&mut cmd)
        .await
        .map_err(|e| ToolError::Execution(format!("cargo check failed: {e}")))?;

    let stdout = bounded_text(&output.stdout);
    let stderr = bounded_text(&output.stderr);

    if !output.status.success() {
        return Err(ToolError::Execution(format!(
            "cargo check failed:\n{}",
            stderr
        )));
    }

    Ok(ToolResult {
        output: stdout.clone(),
        structured: json!({
            "action": "check",
            "success": true
        }),
    })
}
```

**Ошибки и таймауты:** 120 с; ошибки компиляции → `Execution("cargo check failed:\n<stderr>")`.
**Sandbox / ограничения путей / whitelist:** `ShellExecute`; единственный необязательный флаг — `-p`; `cwd` фиксирован.
**ОС:** Windows / macOS / Linux.

---

### 6.4 Приложения (`app_open`, `app_list`)

Каталог приложений — это allow-list: инструмент принимает **название**, а путь берётся из
каталога. Поэтому подставить произвольный exe через `app_open` нельзя.

**Файл:** `crates/tool-runtime/src/app_catalog.rs:41-48` — откуда берётся каталог

```rust
pub fn default_catalog() -> AppCatalog {
    let data_dir = std::env::var_os("EVOHIME_DATA_DIR")
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var_os("LOCALAPPDATA").map(|value| PathBuf::from(value).join("EvoHime"))
        });
    AppCatalog::discover(data_dir.as_deref())
}
```

**Файл:** `crates/tool-runtime/src/app_catalog.rs:616-671` — запуск: `CreateProcess` на Windows
с `DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP | CREATE_BREAKAWAY_FROM_JOB` и повтором без
breakaway при `os error 5`; на не-Windows — обычный `spawn`.

```rust
/// Запуск приложения. Возвращает pid.
///
/// Процесс отвязывается от job object супервизора: открытое приложение
/// принадлежит пользователю, а не Core, и переживает его перезапуск. Если job
/// отвязку запрещает, запуск повторяется без флага — приложение всё равно
/// откроется, просто разделит судьбу Core.
pub fn launch(entry: &AppEntry) -> std::io::Result<u32> {
    if !entry.exec.is_file() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::NotFound,
            format!("исполняемый файл не найден: {}", entry.exec.display()),
        ));
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;

        const DETACHED_PROCESS: u32 = 0x0000_0008;
        const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
        const CREATE_BREAKAWAY_FROM_JOB: u32 = 0x0100_0000;

        let spawn = |flags: u32| {
            let mut command = std::process::Command::new(&entry.exec);
            command
                .args(&entry.args)
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .creation_flags(flags);
            if let Some(parent) = entry.exec.parent() {
                command.current_dir(parent);
            }
            crate::shell_env::apply_scrubbed_env_std(&mut command);
            command.spawn()
        };
        let flags = DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP | CREATE_BREAKAWAY_FROM_JOB;
        match spawn(flags) {
            Ok(child) => Ok(child.id()),
            Err(error) if error.raw_os_error() == Some(5) => {
                let child = spawn(DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP)?;
                Ok(child.id())
            }
            Err(error) => Err(error),
        }
    }
    #[cfg(not(windows))]
    {
        let mut command = std::process::Command::new(&entry.exec);
        command
            .args(&entry.args)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null());
        Ok(command.spawn()?.id())
    }
}
```

#### `app_open`
**Файл:** `crates/tool-runtime/src/tools/app.rs:42-87`
**Что делает:** Находит приложение по названию/алиасу/категории в каталоге и запускает его,
возвращая `app_id`, `title`, `path`, `pid`. Неоднозначность и отсутствие — ошибка ввода.
**Регистрация (константы и запись в registry):**

```rust
// crates/tool-runtime/src/tools/app.rs:14-18
pub const OPEN_NAME: &str = "app_open";
pub const OPEN_DESCRIPTION: &str =
    "Open a desktop application from the local application catalog by name";
pub const OPEN_PERMISSIONS: &[Permission] = &[Permission::ShellExecute];
pub const OPEN_TIMEOUT: Duration = Duration::from_secs(15);
```

```rust
// crates/tool-runtime/src/registry.rs:826-832
        // ======== Desktop Applications ========
        registry.register(ToolDefinition {
            name: tools::app::OPEN_NAME,
            description: tools::app::OPEN_DESCRIPTION,
            permissions: tools::app::OPEN_PERMISSIONS,
            timeout: tools::app::OPEN_TIMEOUT,
        });
```

Дополнительно для approval-превью (карточка «Открыть приложение», параметр — название):

```rust
// crates/tool-runtime/src/registry.rs:1913-1921
        tools::app::OPEN_NAME => ApprovalPreview {
            kind: "app_open".into(),
            summary: "Открыть приложение".into(),
            command: input.get("app").and_then(Value::as_str).map(str::to_string),
            cwd: None,
            path: None,
            details: None,
            truncated: false,
        },
```

**Схема аргументов:**

```rust
// crates/tool-runtime/src/manifest.rs:479-482
        "app_open" => object(
            serde_json::json!({"app":string("Application name or alias from the local catalog")}),
            &["app"],
        ),
```

```rust
// crates/tool-runtime/src/tools/app.rs:29-32
#[derive(Debug, Deserialize)]
struct OpenInput {
    app: String,
}
```

**Валидация аргументов:**

```rust
// crates/tool-runtime/src/tools/app.rs:43-70
    let input: OpenInput =
        serde_json::from_value(value).map_err(|error| ToolError::InvalidInput {
            tool: OPEN_NAME.to_string(),
            message: error.to_string(),
        })?;
    let catalog = crate::app_catalog::default_catalog();
    let entry = match catalog.resolve(&input.app) {
        crate::app_catalog::Resolution::Found(entry) => entry,
        crate::app_catalog::Resolution::Ambiguous(titles) => {
            return Err(ToolError::InvalidInput {
                tool: OPEN_NAME.to_string(),
                message: format!(
                    "название подходит нескольким приложениям: {}",
                    titles.join(", ")
                ),
            })
        }
        crate::app_catalog::Resolution::NotFound => {
            return Err(ToolError::InvalidInput {
                tool: OPEN_NAME.to_string(),
                message: format!(
                    "приложение «{}» не найдено в каталоге; доступные: {}",
                    input.app,
                    sample_titles(&catalog)
                ),
            })
        }
    };
```

**Исполнение:**

```rust
// crates/tool-runtime/src/tools/app.rs:71-87
    let launched = tokio::task::spawn_blocking({
        let entry = entry.clone();
        move || crate::app_catalog::launch(&entry)
    })
    .await
    .map_err(|error| ToolError::Execution(format!("launch task failed: {error}")))?;
    let pid = launched.map_err(|error| ToolError::Execution(format!("launch failed: {error}")))?;
    Ok(ToolResult {
        output: format!("Открыто: {}", entry.title),
        structured: json!({
            "app_id": entry.id,
            "title": entry.title,
            "path": entry.exec.display().to_string(),
            "pid": pid,
        }),
    })
}
```

**Ошибки и таймауты:** 15 с; `InvalidInput` для «не найдено» и «подходит несколько» (со списком доступных названий, `sample_titles` — первые 12); ошибка `spawn_blocking` → `Execution("launch task failed: …")`; ошибка запуска → `Execution("launch failed: …")`. Политика разрешений: `ShellExecute`, риск `Medium`.
**Sandbox / ограничения путей / whitelist:** путь из входа не принимается вообще — только ключ каталога; каталог наполняется из 1) встроенного списка Windows (`%SystemRoot%\System32\…`, только существующие файлы), 2) `App Paths` реестра (HKCU/HKLM, 32/64-битные представления), 3) пользовательского `app-catalog.json` в data dir (≤ 256 КиБ, только записи с существующим файлом), всего ≤ 512 записей; каталог схлопывает дубликаты по `id`; запуск идёт без оболочки, аргументы — списком, среда «выскоблена» (`apply_scrubbed_env_std`); процесс отвязывается от job-объекта Core.
**ОС:** Windows-only по существу: `launch` под `cfg(windows)` использует `CreateProcess` с `creation_flags`, а каталог наполняется из `SystemRoot` и `App Paths` (на не-Windows `read_app_paths` возвращает пустой список, `builtin_entries` тоже фактически пуст, остаётся только пользовательский JSON).

---

#### `app_list`
**Файл:** `crates/tool-runtime/src/tools/app.rs:89-144`
**Что делает:** Показывает доступные приложения (`app_id`, `title`, `aliases`), фильтруя по подстроке
названия/алиаса/`id` и ограничивая выдачу.
**Регистрация (константы и запись в registry):**

```rust
// crates/tool-runtime/src/tools/app.rs:20-27
pub const LIST_NAME: &str = "app_list";
pub const LIST_DESCRIPTION: &str = "List the applications that app_open can open";
pub const LIST_PERMISSIONS: &[Permission] = &[Permission::FilesystemRead];
pub const LIST_TIMEOUT: Duration = Duration::from_secs(10);

/// Сколько записей возвращает `app_list` без явного запроса: каталог машины
/// может быть в сотни строк, а контекст модели — нет.
const DEFAULT_LIST_LIMIT: usize = 60;
```

```rust
// crates/tool-runtime/src/registry.rs:833-838
        registry.register(ToolDefinition {
            name: tools::app::LIST_NAME,
            description: tools::app::LIST_DESCRIPTION,
            permissions: tools::app::LIST_PERMISSIONS,
            timeout: tools::app::LIST_TIMEOUT,
        });
```

**Схема аргументов:**

```rust
// crates/tool-runtime/src/manifest.rs:483-486
        "app_list" => object(
            serde_json::json!({"query":string("Optional substring filter"),"limit":integer()}),
            &[],
        ),
```

```rust
// crates/tool-runtime/src/tools/app.rs:34-40
#[derive(Debug, Default, Deserialize)]
struct ListInput {
    #[serde(default)]
    query: Option<String>,
    #[serde(default)]
    limit: Option<usize>,
}
```

**Валидация аргументов:**

```rust
// crates/tool-runtime/src/tools/app.rs:90-104
    let input: ListInput = if value.is_null() {
        ListInput::default()
    } else {
        serde_json::from_value(value).map_err(|error| ToolError::InvalidInput {
            tool: LIST_NAME.to_string(),
            message: error.to_string(),
        })?
    };
    let catalog = crate::app_catalog::default_catalog();
    let needle = input
        .query
        .as_deref()
        .map(crate::app_catalog::normalize)
        .filter(|value| !value.is_empty());
    let limit = input.limit.unwrap_or(DEFAULT_LIST_LIMIT).clamp(1, 200);
```

`limit` жёстко зажимается в 1..=200, по умолчанию 60; `null`-вход трактуется как пустые аргументы.

**Исполнение:**

```rust
// crates/tool-runtime/src/tools/app.rs:105-144
    let matched: Vec<_> = catalog
        .entries()
        .iter()
        .filter(|entry| match needle.as_deref() {
            None => true,
            Some(needle) => {
                crate::app_catalog::normalize(&entry.title).contains(needle)
                    || entry.id.contains(needle)
                    || entry
                        .aliases
                        .iter()
                        .any(|alias| crate::app_catalog::normalize(alias).contains(needle))
            }
        })
        .take(limit)
        .map(|entry| {
            json!({
                "app_id": entry.id,
                "title": entry.title,
                "aliases": entry.aliases,
            })
        })
        .collect();
    let output = if matched.is_empty() {
        "Каталог приложений пуст".to_string()
    } else {
        matched
            .iter()
            .filter_map(|entry| entry.get("title").and_then(serde_json::Value::as_str))
            .collect::<Vec<_>>()
            .join(", ")
    };
    Ok(ToolResult {
        output,
        structured: json!({
            "apps": matched,
            "total": catalog.entries().len(),
        }),
    })
}
```

**Ошибки и таймауты:** 10 с; невалидный JSON → `InvalidInput`; пустой результат — не ошибка (текст «Каталог приложений пуст»); ошибок ввода больше нет.
**Sandbox / ограничения путей / whitelist:** право `FilesystemRead` — только чтение каталога (системные пути + реестр + `app-catalog.json` в data dir); путей из входа нет; `total` — полный размер каталога, `apps` — не более `limit`.
**ОС:** Windows-ориентирован (реестр `App Paths` и `%SystemRoot%` есть только на Windows); на других ОС список останется практически пустым, хотя код компилируется и работает.

---

#### Сводка по ОС и источникам

- Git-инструменты (`git_branch_*`, `git_merge`, `git_reset`, `git_revert`, `git_cherry_pick`, `git_rebase`, `git_tag_*`, `git_stash_*`, `git_remote_*`, `git_worktree_*`) — кроссплатформенные, нужен `git` в PATH; `git_branch_switch` требует git ≥ 2.23, worktree — git ≥ 2.5.
- Cargo-инструменты — кроссплатформенные, нужен `cargo` в PATH; `cargo_fmt` дополнительно требует `rustfmt`, `cargo_clippy` — `cargo-clippy`.
- `app_open`/`app_list` — Windows-only по каталогу (`%SystemRoot%`, `App Paths`) и по способу запуска (`CreateProcess` с `creation_flags`).
- Ни один из инструментов этого раздела не принимает путь/директорию исполнения: `cwd` — всегда `ctx.workspace_root`, а у worktree-инструментов путь принудительно Core-owned.

## 7. Сеть, браузер, MCP, изображения и архивы

Все инструменты раздела регистрируются в `ToolRegistry::bootstrap` (`crates/tool-runtime/src/registry.rs`) и диспетчеризуются через единый `dispatch_builtin`. Таймаут, права и отмена применяются в `ToolRegistry::execute_with_cancellation` (`registry.rs:1266-1274`): `tokio::time::timeout(definition.timeout, execution)` либо `ToolError::TimedOut`. Сетевые инструменты дополнительно проходят SSRF-проверки из `crates/tool-runtime/src/ssrf.rs`.

#### `web_fetch`
**Файл:** `crates/tool-runtime/src/tools/http.rs`

**Что делает:** делает GET-запрос по URL и возвращает ограниченный текст ответа с метаданными (финальный URL, статус, content-type, признак обрезки). Предназначен для API, JSON, XML и сырых ответов.

**Регистрация (константы и запись в registry):**
`crates/tool-runtime/src/tools/http.rs:10-16`
```rust
pub const NAME: &str = "web_fetch";
pub const DESCRIPTION: &str = "Use for APIs, JSON, XML, or when you need the raw response. For rendered HTML text use browser_open_page.";
pub const PERMISSIONS: &[Permission] = &[Permission::BrowserAccess];
pub const TIMEOUT: Duration = Duration::from_secs(20);
const DEFAULT_MAX_CHARS: usize = 8_000;
const MAX_MAX_CHARS: usize = 20_000;
pub(crate) const MAX_RESPONSE_BYTES: usize = 256 * 1024;
```
`crates/tool-runtime/src/registry.rs:638-643`
```rust
        registry.register(ToolDefinition {
            name: tools::http::NAME,
            description: tools::http::DESCRIPTION,
            permissions: tools::http::PERMISSIONS,
            timeout: tools::http::TIMEOUT,
        });
```

**Схема аргументов:**
`crates/tool-runtime/src/manifest.rs:471-474`
```rust
        "browser_open_page" | "web_fetch" => object(
            serde_json::json!({"url":string("URL resolved by policy"),"max_chars":integer(),"timeout_ms":integer()}),
            &["url"],
        ),
```
Rust-структура входа — `crates/tool-runtime/src/tools/http.rs:18-25`:
```rust
#[derive(Debug, Deserialize)]
struct Input {
    url: String,
    #[serde(default)]
    max_chars: Option<usize>,
    #[serde(default)]
    timeout_ms: Option<u64>,
}
```

**Валидация аргументов:**
`crates/tool-runtime/src/tools/http.rs:27-44`
```rust
pub async fn fetch(ctx: &ToolContext, value: serde_json::Value) -> Result<ToolResult, ToolError> {
    let _ = ctx.sandbox()?;
    let input: Input = serde_json::from_value(value).map_err(|error| ToolError::InvalidInput {
        tool: NAME.to_string(),
        message: error.to_string(),
    })?;
    let source_url = input.url.clone();
    let url = validate_url(&source_url)?;
    let timeout = Duration::from_millis(
        input
            .timeout_ms
            .unwrap_or(TIMEOUT.as_millis() as u64)
            .clamp(1, TIMEOUT.as_millis() as u64),
    );
    let max_chars = input
        .max_chars
        .unwrap_or(DEFAULT_MAX_CHARS)
        .clamp(1, MAX_MAX_CHARS);
```
`crates/tool-runtime/src/tools/http.rs:125-135`
```rust
fn validate_url(value: &str) -> Result<Url, ToolError> {
    let url = Url::parse(value).map_err(|error| ToolError::InvalidInput {
        tool: NAME.to_string(),
        message: error.to_string(),
    })?;
    ssrf::assert_safe_http_url(&url).map_err(|message| ToolError::InvalidInput {
        tool: NAME.to_string(),
        message,
    })?;
    Ok(url)
}
```

**Исполнение:**
`crates/tool-runtime/src/tools/http.rs:45-97`
```rust
    let client = Client::builder()
        .timeout(timeout)
        .redirect(Policy::custom(|attempt| {
            if ssrf::assert_safe_http_url(attempt.url()).is_ok() {
                attempt.follow()
            } else {
                attempt.stop()
            }
        }))
        .user_agent("EvoHime/0.1 web_fetch")
        .build()
        .map_err(|error| ToolError::Execution(format!("client setup failed: {error}")))?;
    let response = client
        .get(url)
        .send()
        .await
        .map_err(|error| ToolError::Execution(format!("http request failed: {error}")))?;
    ssrf::assert_safe_peer(response.remote_addr()).map_err(|message| ToolError::InvalidInput {
        tool: NAME.to_string(),
        message: format!("ssrf blocked connection peer: {message}"),
    })?;
    let status = response.status();
    let final_url = response.url().clone();
    ssrf::assert_safe_http_url(&final_url).map_err(|message| ToolError::InvalidInput {
        tool: NAME.to_string(),
        message: format!("ssrf blocked final url: {message}"),
    })?;
    let content_type = response
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .map(str::to_string);
    let body = read_bounded_body(response).await?;
    if !status.is_success() {
        return Err(ToolError::Execution(format!(
            "http endpoint returned {}: {}",
            status,
            truncate(&body, 2_000)
        )));
    }
    let text = truncate(&body, max_chars);
    Ok(ToolResult {
        output: text.clone(),
        structured: json!({
            "url": source_url,
            "final_url": final_url.as_str(),
            "status_code": status.as_u16(),
            "content_type": content_type,
            "text": text,
            "truncated": body.chars().count() > max_chars,
        }),
    })
}
```
`crates/tool-runtime/src/tools/http.rs:99-123`
```rust
pub(crate) async fn read_bounded_body(response: reqwest::Response) -> Result<String, ToolError> {
    if response
        .content_length()
        .is_some_and(|length| length > MAX_RESPONSE_BYTES as u64)
    {
        return Err(ToolError::Execution(format!(
            "http response body exceeds {} bytes",
            MAX_RESPONSE_BYTES
        )));
    }
    let mut bytes = Vec::new();
    let mut stream = response.bytes_stream();
    while let Some(chunk) = stream.next().await {
        let chunk = chunk
            .map_err(|error| ToolError::Execution(format!("failed to read response: {error}")))?;
        if bytes.len().saturating_add(chunk.len()) > MAX_RESPONSE_BYTES {
            return Err(ToolError::Execution(format!(
                "http response body exceeds {} bytes",
                MAX_RESPONSE_BYTES
            )));
        }
        bytes.extend_from_slice(&chunk);
    }
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}
```

**Ошибки и таймауты:** `serde_json::from_value` → `ToolError::InvalidInput`; невалидный/запрещённый URL → `InvalidInput`; ошибка транспорта, клиента и превышение тела → `Execution`; HTTP-статус не 2xx → `Execution` с усечённым телом. Таймаут: `timeout_ms` по умолчанию и максимум 20 000 мс (жёстко зажат через `clamp(1, TIMEOUT)`), плюс внешний `TIMEOUT` registry на 20 с; отмена — `tool cancelled`.

**Sandbox / ограничения путей / whitelist / SSRF:** `ctx.sandbox()?` вызывается для проверки workspace, но файлы не читаются. `validate_url` → `ssrf::assert_safe_http_url`: только `http`/`https`, запрет credentials в URL, запрет `localhost`, `*.localhost`, `*.local`, `*.internal`, `metadata*`, блокировка loopback/private/link-local/CGNAT/multicast/unspecified/`169.254.169.254` (IPv4 и IPv6, включая IPv4-mapped), а для доменов — DNS-резолв с проверкой каждого адреса. Редиректы ограничены кастомной `Policy::custom` (небезопасный target → `attempt.stop()`), после ответа проверяется реальный peer (`assert_safe_peer`, закрывает DNS-rebinding) и финальный URL. Размер тела ограничен `MAX_RESPONSE_BYTES = 256 КиБ` на двух уровнях: `Content-Length` и потоковое чтение. Escape hatch: `EVOHIME_SSRF_ALLOW_PRIVATE=1`.

**ОС:** Windows, Linux, macOS (нужен сетевой доступ; чистый `reqwest`, без внешних программ).

#### `browser_open_page`
**Файл:** `crates/tool-runtime/src/tools/browser.rs`

**Что делает:** скачивает HTML-страницу, парсит её (`scraper`) и отдаёт title, `meta[name=description]`, основной текст `body` и первые 12 ссылок `a[href]` с абсолютными адресами.

**Регистрация (константы и запись в registry):**
`crates/tool-runtime/src/tools/browser.rs:9-31`
```rust
/// Registry identifier for opening and summarizing a web page.
pub const OPEN_NAME: &str = "browser_open_page";
/// Short catalog description for [`open`].
pub const OPEN_DESCRIPTION: &str =
    "Use for HTML pages you want to read as text. For APIs, JSON, or raw bytes use web_fetch.";
/// Permission required to fetch a page for [`open`].
pub const OPEN_PERMISSIONS: &[Permission] = &[Permission::BrowserAccess];
/// Maximum duration for a page-open request.
pub const OPEN_TIMEOUT: Duration = Duration::from_secs(20);

/// Registry identifier for extracting selected page elements.
pub const EXTRACT_NAME: &str = "browser_extract";
/// Short catalog description for [`extract`].
pub const EXTRACT_DESCRIPTION: &str = "Extract specific elements from a web page using a CSS selector. Use when you know the selector; for a full-page text summary use browser_open_page.";
/// Permission required to fetch a page for [`extract`].
pub const EXTRACT_PERMISSIONS: &[Permission] = &[Permission::BrowserAccess];
/// Maximum duration for an extraction request.
pub const EXTRACT_TIMEOUT: Duration = Duration::from_secs(20);

const DEFAULT_OPEN_LIMIT: usize = 4_000;
const MAX_OPEN_LIMIT: usize = 12_000;
const DEFAULT_EXTRACT_LIMIT: usize = 12;
const MAX_EXTRACT_LIMIT: usize = 100;
```
`crates/tool-runtime/src/registry.rs:590-595`
```rust
        registry.register(ToolDefinition {
            name: tools::browser::OPEN_NAME,
            description: tools::browser::OPEN_DESCRIPTION,
            permissions: tools::browser::OPEN_PERMISSIONS,
            timeout: tools::browser::OPEN_TIMEOUT,
        });
```

**Схема аргументов:**
`crates/tool-runtime/src/manifest.rs:471-474`
```rust
        "browser_open_page" | "web_fetch" => object(
            serde_json::json!({"url":string("URL resolved by policy"),"max_chars":integer(),"timeout_ms":integer()}),
            &["url"],
        ),
```

**Валидация аргументов:**
`crates/tool-runtime/src/tools/browser.rs:63-74`
```rust
pub async fn open(ctx: &ToolContext, value: Value) -> Result<ToolResult, ToolError> {
    let _ = ctx.sandbox()?;
    let input: OpenInput =
        serde_json::from_value(value).map_err(|error| ToolError::InvalidInput {
            tool: OPEN_NAME.to_string(),
            message: error.to_string(),
        })?;

    let source_url = input.url.clone();
    let url = validate_url(&source_url, OPEN_NAME)?;
    let timeout = timeout_from_input(input.timeout_ms, OPEN_TIMEOUT);
    let page = fetch_page(url, timeout).await?;
```
`crates/tool-runtime/src/tools/browser.rs:226-244`
```rust
fn validate_url(value: &str, tool: &str) -> Result<Url, ToolError> {
    let url = Url::parse(value).map_err(|error| ToolError::InvalidInput {
        tool: tool.to_string(),
        message: error.to_string(),
    })?;
    ssrf::assert_safe_http_url(&url).map_err(|message| ToolError::InvalidInput {
        tool: tool.to_string(),
        message,
    })?;
    Ok(url)
}

fn timeout_from_input(timeout_ms: Option<u64>, default_timeout: Duration) -> Duration {
    Duration::from_millis(
        timeout_ms
            .unwrap_or(default_timeout.as_millis() as u64)
            .min(default_timeout.as_millis() as u64),
    )
}
```

**Исполнение:**
`crates/tool-runtime/src/tools/browser.rs:75-105`
```rust
    let document = Html::parse_document(&page.body);

    let title = extract_first_text(&document, "title");
    let description = extract_meta_content(&document, "meta[name=\"description\"]");
    let text = extract_body_text(&document);
    let limit = input
        .max_chars
        .unwrap_or(DEFAULT_OPEN_LIMIT)
        .clamp(1, MAX_OPEN_LIMIT);
    let preview = truncate(&text, limit);
    let links = extract_links(&document, &page.final_url, 12);

    Ok(ToolResult {
        output: render_open_output(
            &page.final_url,
            title.as_deref(),
            description.as_deref(),
            &preview,
            &links,
        ),
        structured: json!({
            "url": source_url,
            "final_url": page.final_url.as_str(),
            "status_code": page.status_code,
            "title": title,
            "description": description,
            "text": preview,
            "links": links,
        }),
    })
}
```
`crates/tool-runtime/src/tools/browser.rs:179-224`
```rust
async fn fetch_page(url: Url, timeout: Duration) -> Result<Page, ToolError> {
    let client = Client::builder()
        .timeout(timeout)
        .redirect(Policy::custom(|attempt| {
            if ssrf::assert_safe_http_url(attempt.url()).is_ok() {
                attempt.follow()
            } else {
                attempt.stop()
            }
        }))
        .user_agent("EvoHime/0.1 browser tool")
        .build()
        .map_err(|error| ToolError::Execution(format!("client setup failed: {error}")))?;

    let response = client
        .get(url.clone())
        .send()
        .await
        .map_err(|error| ToolError::Execution(format!("browser request failed: {error}")))?;

    ssrf::assert_safe_peer(response.remote_addr()).map_err(|message| ToolError::InvalidInput {
        tool: "browser".to_string(),
        message: format!("ssrf blocked connection peer: {message}"),
    })?;
    let status = response.status();
    let final_url = response.url().clone();
    ssrf::assert_safe_http_url(&final_url).map_err(|message| ToolError::InvalidInput {
        tool: "browser".to_string(),
        message: format!("ssrf blocked final url: {message}"),
    })?;
    let body = crate::tools::http::read_bounded_body(response).await?;

    if !status.is_success() {
        return Err(ToolError::Execution(format!(
            "browser endpoint returned {}: {}",
            status,
            truncate(&body, 2_000)
        )));
    }

    Ok(Page {
        final_url,
        status_code: status.as_u16(),
        body,
    })
}
```

**Ошибки и таймауты:** невалидный URL/селектор → `InvalidInput`; ошибка клиента/транспорта, не-2xx статус, превышение тела → `Execution`; внешний таймаут 20 с, `timeout_ms` может только сократить его (`.min(default)`).

**Sandbox / ограничения путей / whitelist / SSRF:** тот же SSRF-контур, что у `web_fetch` (`assert_safe_http_url` до запроса, на каждом редиректе, для peer и финального URL), плюс общий лимит тела 256 КиБ из `http::read_bounded_body`. Превью текста ограничено снизу/сверху (`clamp(1, 12 000)`), итоговый рендер дополнительно усечён до 8 000 символов, ссылок — не более 12.

**ОС:** Windows, Linux, macOS.

#### `browser_extract`
**Файл:** `crates/tool-runtime/src/tools/browser.rs`

**Что делает:** скачивает страницу и возвращает первые N элементов, найденных CSS-селектором, с их текстом и, при указании, значением одного атрибута.

**Регистрация (константы и запись в registry):**
`crates/tool-runtime/src/tools/browser.rs:19-31`
```rust
/// Registry identifier for extracting selected page elements.
pub const EXTRACT_NAME: &str = "browser_extract";
/// Short catalog description for [`extract`].
pub const EXTRACT_DESCRIPTION: &str = "Extract specific elements from a web page using a CSS selector. Use when you know the selector; for a full-page text summary use browser_open_page.";
/// Permission required to fetch a page for [`extract`].
pub const EXTRACT_PERMISSIONS: &[Permission] = &[Permission::BrowserAccess];
/// Maximum duration for an extraction request.
pub const EXTRACT_TIMEOUT: Duration = Duration::from_secs(20);

const DEFAULT_OPEN_LIMIT: usize = 4_000;
const MAX_OPEN_LIMIT: usize = 12_000;
const DEFAULT_EXTRACT_LIMIT: usize = 12;
const MAX_EXTRACT_LIMIT: usize = 100;
```
`crates/tool-runtime/src/registry.rs:596-601`
```rust
        registry.register(ToolDefinition {
            name: tools::browser::EXTRACT_NAME,
            description: tools::browser::EXTRACT_DESCRIPTION,
            permissions: tools::browser::EXTRACT_PERMISSIONS,
            timeout: tools::browser::EXTRACT_TIMEOUT,
        });
```

**Схема аргументов:**
`crates/tool-runtime/src/manifest.rs:475-478`
```rust
        "browser_extract" => object(
            serde_json::json!({"url":string("URL"),"selector":string("CSS selector"),"attribute":string("Optional attribute"),"limit":integer(),"timeout_ms":integer()}),
            &["url", "selector"],
        ),
```

**Валидация аргументов:**
`crates/tool-runtime/src/tools/browser.rs:117-137`
```rust
pub async fn extract(ctx: &ToolContext, value: Value) -> Result<ToolResult, ToolError> {
    let _ = ctx.sandbox()?;
    let input: ExtractInput =
        serde_json::from_value(value).map_err(|error| ToolError::InvalidInput {
            tool: EXTRACT_NAME.to_string(),
            message: error.to_string(),
        })?;

    let source_url = input.url.clone();
    let url = validate_url(&source_url, EXTRACT_NAME)?;
    let timeout = timeout_from_input(input.timeout_ms, EXTRACT_TIMEOUT);
    let page = fetch_page(url, timeout).await?;
    let document = Html::parse_document(&page.body);
    let selector = Selector::parse(&input.selector).map_err(|error| ToolError::InvalidInput {
        tool: EXTRACT_NAME.to_string(),
        message: format!("invalid selector: {error}"),
    })?;
    let limit = input
        .limit
        .unwrap_or(DEFAULT_EXTRACT_LIMIT)
        .clamp(1, MAX_EXTRACT_LIMIT);
```

**Исполнение:**
`crates/tool-runtime/src/tools/browser.rs:138-171`
```rust
    let items = document
        .select(&selector)
        .take(limit)
        .map(|element| {
            let text = collapse_whitespace(&element.text().collect::<Vec<_>>().join(" "));
            let attribute_value = input
                .attribute
                .as_deref()
                .and_then(|attribute| element.value().attr(attribute))
                .map(|value| value.to_string());

            match attribute_value {
                Some(attribute) => json!({
                    "text": text,
                    "attribute": attribute,
                }),
                None => json!({
                    "text": text,
                }),
            }
        })
        .collect::<Vec<_>>();

    Ok(ToolResult {
        output: serde_json::to_string_pretty(&items).unwrap_or_else(|_| "[]".to_string()),
        structured: json!({
            "url": source_url,
            "final_url": page.final_url.as_str(),
            "selector": input.selector,
            "count": items.len(),
            "items": items,
        }),
    })
}
```

**Ошибки и таймауты:** ошибка разбора входа, URL или CSS-селектора → `InvalidInput`; транспорт/статус/размер тела → `Execution`; лимит `limit` зажат в `1..=100`, `timeout_ms` не больше 20 000 мс.

**Sandbox / ограничения путей / whitelist / SSRF:** идентичен `browser_open_page`: SSRF-проверки на входе, редиректах, peer и финальном URL, тело ≤ 256 КиБ.

**ОС:** Windows, Linux, macOS.

#### `browser_session_navigate`
**Файл:** `crates/tool-runtime/src/tools/browser_session.rs`

**Что делает:** ничего. Это retired-идентификатор удалённой raw-CDP реализации: вызов всегда завершается ошибкой `legacy_disabled`. Авторитетная поверхность — типизированный Core IPC browser surface.

**Регистрация (константы и запись в registry):**
`crates/tool-runtime/src/tools/browser_session.rs:1-16`
```rust
//! Stable browser-session tool identifiers kept for compatibility diagnostics.
//!
//! The typed Core IPC browser surface is authoritative. The former raw CDP
//! implementation was unreachable from the production router and is removed;
//! these names now fail closed while callers migrate to the typed surface.

use crate::{ToolContext, ToolError, ToolResult};
use evohime_permissions::Permission;
use serde_json::Value;
use std::time::Duration;

pub const NAVIGATE_NAME: &str = "browser_session_navigate";
pub const NAVIGATE_DESCRIPTION: &str =
    "Navigate the task's persistent browser tab to a URL (CDP session reuse)";
pub const NAVIGATE_PERMISSIONS: &[Permission] = &[Permission::BrowserAccess];
pub const NAVIGATE_TIMEOUT: Duration = Duration::from_secs(30);
```
`crates/tool-runtime/src/registry.rs:602-607`
```rust
        registry.register(ToolDefinition {
            name: tools::browser_session::NAVIGATE_NAME,
            description: tools::browser_session::NAVIGATE_DESCRIPTION,
            permissions: tools::browser_session::NAVIGATE_PERMISSIONS,
            timeout: tools::browser_session::NAVIGATE_TIMEOUT,
        });
```

**Схема аргументов:**
`crates/tool-runtime/src/manifest.rs:567-575`
```rust
        // Retired raw CDP names stay registered for diagnostics only: the
        // executor always fails closed with `legacy_disabled`, and the typed
        // Core IPC browser surface is the supported path.
        "browser_session_navigate"
        | "browser_session_read"
        | "browser_session_click"
        | "browser_session_screenshot"
        | "browser_session_type"
        | "browser_session_close" => object(serde_json::json!({}), &[]),
```

**Валидация аргументов:** отсутствует. `legacy_disabled` не читает вход вообще (`_input`), схема — закрытый пустой объект (`properties: {}`, `required: []`, `additionalProperties: false`).

**Исполнение:**
`crates/tool-runtime/src/registry.rs:1348-1350`
```rust
            tools::browser_session::NAVIGATE_NAME => {
                tools::browser_session::legacy_disabled(ctx, input).await
            }
```

**Ошибки и таймауты:** всегда `ToolError::Execution("legacy_disabled")`. Таймаут 30 с из регистрации фактически не достигается.

**Sandbox / ограничения путей / whitelist / SSRF:** нет сетевого и файлового доступа — заглушка ничего не делает. Почему `legacy_disabled`: реализация raw CDP была недостижима из production-router и удалена, а имя оставлено ради сохранённых диалогов и legacy текстовых вызовов; при этом Core исключает эти id из каталога модели (`adaptive_tool_catalog::build_projection` отбрасывает `RETIRED_TOOL_IDS`, `crates/evohime-core/src/adaptive_tool_catalog.rs:132`), потому что «инструмент, который всегда падает, хуже отсутствующего».

**ОС:** Windows, Linux, macOS (платформозависимого кода нет).

#### `browser_session_read`
**Файл:** `crates/tool-runtime/src/tools/browser_session.rs`

**Что делает:** ничего; retired-имя, всегда `legacy_disabled`.

**Регистрация (константы и запись в registry):**
`crates/tool-runtime/src/tools/browser_session.rs:18-22`
```rust
pub const READ_NAME: &str = "browser_session_read";
pub const READ_DESCRIPTION: &str =
    "Read the current page of the task's browser tab without re-navigating";
pub const READ_PERMISSIONS: &[Permission] = &[Permission::BrowserAccess];
pub const READ_TIMEOUT: Duration = Duration::from_secs(30);
```
`crates/tool-runtime/src/registry.rs:608-613`
```rust
        registry.register(ToolDefinition {
            name: tools::browser_session::READ_NAME,
            description: tools::browser_session::READ_DESCRIPTION,
            permissions: tools::browser_session::READ_PERMISSIONS,
            timeout: tools::browser_session::READ_TIMEOUT,
        });
```

**Схема аргументов:**
`crates/tool-runtime/src/manifest.rs:570-575`
```rust
        "browser_session_navigate"
        | "browser_session_read"
        | "browser_session_click"
        | "browser_session_screenshot"
        | "browser_session_type"
        | "browser_session_close" => object(serde_json::json!({}), &[]),
```

**Валидация аргументов:** отсутствует — вход игнорируется.

**Исполнение:**
`crates/tool-runtime/src/registry.rs:1351-1353`
```rust
            tools::browser_session::READ_NAME => {
                tools::browser_session::legacy_disabled(ctx, input).await
            }
```

**Ошибки и таймауты:** всегда `Execution("legacy_disabled")`.

**Sandbox / ограничения путей / whitelist / SSRF:** нет; retired и отфильтрован из каталога модели (`evohime_tool_runtime::RETIRED_TOOL_IDS`).

**ОС:** Windows, Linux, macOS.

#### `browser_session_click`
**Файл:** `crates/tool-runtime/src/tools/browser_session.rs`

**Что делает:** ничего; retired-имя, всегда `legacy_disabled`.

**Регистрация (константы и запись в registry):**
`crates/tool-runtime/src/tools/browser_session.rs:24-28`
```rust
pub const CLICK_NAME: &str = "browser_session_click";
pub const CLICK_DESCRIPTION: &str =
    "Click a CSS selector in the task's browser tab and report the resulting page";
pub const CLICK_PERMISSIONS: &[Permission] = &[Permission::BrowserAccess];
pub const CLICK_TIMEOUT: Duration = Duration::from_secs(30);
```
`crates/tool-runtime/src/registry.rs:614-619`
```rust
        registry.register(ToolDefinition {
            name: tools::browser_session::CLICK_NAME,
            description: tools::browser_session::CLICK_DESCRIPTION,
            permissions: tools::browser_session::CLICK_PERMISSIONS,
            timeout: tools::browser_session::CLICK_TIMEOUT,
        });
```

**Схема аргументов:**
`crates/tool-runtime/src/manifest.rs:570-575`
```rust
        "browser_session_navigate"
        | "browser_session_read"
        | "browser_session_click"
        | "browser_session_screenshot"
        | "browser_session_type"
        | "browser_session_close" => object(serde_json::json!({}), &[]),
```

**Валидация аргументов:** отсутствует — вход игнорируется.

**Исполнение:**
`crates/tool-runtime/src/registry.rs:1354-1356`
```rust
            tools::browser_session::CLICK_NAME => {
                tools::browser_session::legacy_disabled(ctx, input).await
            }
```

**Ошибки и таймауты:** всегда `Execution("legacy_disabled")`.

**Sandbox / ограничения путей / whitelist / SSRF:** нет; retired и отфильтрован из каталога модели.

**ОС:** Windows, Linux, macOS.

#### `browser_session_screenshot`
**Файл:** `crates/tool-runtime/src/tools/browser_session.rs`

**Что делает:** ничего; retired-имя, всегда `legacy_disabled` (PNG больше не создаётся).

**Регистрация (константы и запись в registry):**
`crates/tool-runtime/src/tools/browser_session.rs:30-34`
```rust
pub const SCREENSHOT_NAME: &str = "browser_session_screenshot";
pub const SCREENSHOT_DESCRIPTION: &str =
    "Save a PNG screenshot of the task's browser tab into the workspace";
pub const SCREENSHOT_PERMISSIONS: &[Permission] = &[Permission::BrowserAccess];
pub const SCREENSHOT_TIMEOUT: Duration = Duration::from_secs(30);
```
`crates/tool-runtime/src/registry.rs:620-625`
```rust
        registry.register(ToolDefinition {
            name: tools::browser_session::SCREENSHOT_NAME,
            description: tools::browser_session::SCREENSHOT_DESCRIPTION,
            permissions: tools::browser_session::SCREENSHOT_PERMISSIONS,
            timeout: tools::browser_session::SCREENSHOT_TIMEOUT,
        });
```

**Схема аргументов:**
`crates/tool-runtime/src/manifest.rs:570-575`
```rust
        "browser_session_navigate"
        | "browser_session_read"
        | "browser_session_click"
        | "browser_session_screenshot"
        | "browser_session_type"
        | "browser_session_close" => object(serde_json::json!({}), &[]),
```

**Валидация аргументов:** отсутствует — вход игнорируется.

**Исполнение:**
`crates/tool-runtime/src/registry.rs:1357-1359`
```rust
            tools::browser_session::SCREENSHOT_NAME => {
                tools::browser_session::legacy_disabled(ctx, input).await
            }
```

**Ошибки и таймауты:** всегда `Execution("legacy_disabled")`; файл в workspace не пишется.

**Sandbox / ограничения путей / whitelist / SSRF:** нет файлового/сетевого доступа; retired и отфильтрован из каталога модели.

**ОС:** Windows, Linux, macOS.

#### `browser_session_type`
**Файл:** `crates/tool-runtime/src/tools/browser_session.rs`

**Что делает:** ничего; retired-имя, всегда `legacy_disabled`.

**Регистрация (константы и запись в registry):**
`crates/tool-runtime/src/tools/browser_session.rs:36-40`
```rust
pub const TYPE_NAME: &str = "browser_session_type";
pub const TYPE_DESCRIPTION: &str =
    "Type text into a CSS selector in the task's browser tab (input/change dispatched)";
pub const TYPE_PERMISSIONS: &[Permission] = &[Permission::BrowserAccess];
pub const TYPE_TIMEOUT: Duration = Duration::from_secs(30);
```
`crates/tool-runtime/src/registry.rs:626-631`
```rust
        registry.register(ToolDefinition {
            name: tools::browser_session::TYPE_NAME,
            description: tools::browser_session::TYPE_DESCRIPTION,
            permissions: tools::browser_session::TYPE_PERMISSIONS,
            timeout: tools::browser_session::TYPE_TIMEOUT,
        });
```

**Схема аргументов:**
`crates/tool-runtime/src/manifest.rs:570-575`
```rust
        "browser_session_navigate"
        | "browser_session_read"
        | "browser_session_click"
        | "browser_session_screenshot"
        | "browser_session_type"
        | "browser_session_close" => object(serde_json::json!({}), &[]),
```

**Валидация аргументов:** отсутствует — вход игнорируется.

**Исполнение:**
`crates/tool-runtime/src/registry.rs:1360-1362`
```rust
            tools::browser_session::TYPE_NAME => {
                tools::browser_session::legacy_disabled(ctx, input).await
            }
```

**Ошибки и таймауты:** всегда `Execution("legacy_disabled")`.

**Sandbox / ограничения путей / whitelist / SSRF:** нет; retired и отфильтрован из каталога модели.

**ОС:** Windows, Linux, macOS.

#### `browser_session_close`
**Файл:** `crates/tool-runtime/src/tools/browser_session.rs`

**Что делает:** ничего; retired-имя, всегда `legacy_disabled`.

**Регистрация (константы и запись в registry):**
`crates/tool-runtime/src/tools/browser_session.rs:42-59`
```rust
pub const CLOSE_NAME: &str = "browser_session_close";
pub const CLOSE_DESCRIPTION: &str = "Close the task's persistent browser tab";
pub const CLOSE_PERMISSIONS: &[Permission] = &[Permission::BrowserAccess];

/// Identifiers of the retired raw-CDP browser tools.
///
/// They stay registered so stored conversations and legacy text calls receive
/// the typed `legacy_disabled` refusal, but Core must not advertise them to the
/// model: a tool that always fails is worse than an absent one.
pub const RETIRED_NAMES: &[&str] = &[
    NAVIGATE_NAME,
    READ_NAME,
    CLICK_NAME,
    SCREENSHOT_NAME,
    TYPE_NAME,
    CLOSE_NAME,
];
pub const CLOSE_TIMEOUT: Duration = Duration::from_secs(15);
```
`crates/tool-runtime/src/registry.rs:632-637`
```rust
        registry.register(ToolDefinition {
            name: tools::browser_session::CLOSE_NAME,
            description: tools::browser_session::CLOSE_DESCRIPTION,
            permissions: tools::browser_session::CLOSE_PERMISSIONS,
            timeout: tools::browser_session::CLOSE_TIMEOUT,
        });
```

**Схема аргументов:**
`crates/tool-runtime/src/manifest.rs:570-575`
```rust
        "browser_session_navigate"
        | "browser_session_read"
        | "browser_session_click"
        | "browser_session_screenshot"
        | "browser_session_type"
        | "browser_session_close" => object(serde_json::json!({}), &[]),
```

**Валидация аргументов:** отсутствует — вход игнорируется.

**Исполнение:**
`crates/tool-runtime/src/registry.rs:1363-1365`
```rust
            tools::browser_session::CLOSE_NAME => {
                tools::browser_session::legacy_disabled(ctx, input).await
            }
```
`crates/tool-runtime/src/tools/browser_session.rs:61-64`
```rust
/// Return a stable fail-closed error for the retired legacy tool names.
pub async fn legacy_disabled(_ctx: &ToolContext, _input: Value) -> Result<ToolResult, ToolError> {
    Err(ToolError::Execution("legacy_disabled".into()))
}
```

**Ошибки и таймауты:** всегда `Execution("legacy_disabled")`; таймаут входа 15 с не используется.

**Sandbox / ограничения путей / whitelist / SSRF:** нет; retired и отфильтрован из каталога модели.

**ОС:** Windows, Linux, macOS.

#### `image_generate`
**Файл:** `crates/tool-runtime/src/tools/image_generation.rs` (контракт); исполнение — `crates/evohime-core/src/core_agent_receipts.rs` и Core image runtime.

**Что делает:** объявляет инструмент генерации изображения по явной просьбе пользователя. В tool-runtime — только схема и валидация промпта; саму генерацию выполняет Core выбранной в Settings моделью.

**Регистрация (константы и запись в registry):**
`crates/tool-runtime/src/tools/image_generation.rs:7-16`
```rust
/// Registry identifier for Core-owned image generation.
pub const NAME: &str = "image_generate";
/// Tool description shown to the chat model.
pub const DESCRIPTION: &str = "Generate an image only when the user explicitly asks for one. Core uses the provider and image-capable model selected in Settings.";
/// Image generation follows an explicit chat request and saved provider choice.
pub const PERMISSIONS: &[evohime_permissions::Permission] = &[];
/// Provider calls use the Core image runtime's bounded 120-second deadline.
pub const TIMEOUT: Duration = Duration::from_secs(125);
/// Maximum UTF-8 prompt bytes accepted by the image tool.
pub const MAX_PROMPT_BYTES: usize = 8 * 1024;
```
`crates/tool-runtime/src/registry.rs:925-930`
```rust
        registry.register(ToolDefinition {
            name: tools::image_generation::NAME,
            description: tools::image_generation::DESCRIPTION,
            permissions: tools::image_generation::PERMISSIONS,
            timeout: tools::image_generation::TIMEOUT,
        });
```

**Схема аргументов:**
`crates/tool-runtime/src/tools/image_generation.rs:19-33`
```rust
pub fn input_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "prompt": {
                "type": "string",
                "minLength": 1,
                "maxLength": MAX_PROMPT_BYTES,
                "description": "A clear description of the image to create"
            }
        },
        "required": ["prompt"],
        "additionalProperties": false
    })
}
```
Манифест берёт эту схему напрямую: `crates/tool-runtime/src/manifest.rs:78`
```rust
        "image_generate" => crate::tools::image_generation::input_schema(),
```

**Валидация аргументов:**
`crates/tool-runtime/src/tools/image_generation.rs:36-58`
```rust
pub fn parse_prompt(input: &Value) -> Result<&str, ToolError> {
    let prompt =
        input
            .get("prompt")
            .and_then(Value::as_str)
            .ok_or_else(|| ToolError::InvalidInput {
                tool: NAME.to_owned(),
                message: "prompt is required".into(),
            })?;
    if prompt.trim().is_empty() || prompt.len() > MAX_PROMPT_BYTES {
        return Err(ToolError::InvalidInput {
            tool: NAME.to_owned(),
            message: "prompt is empty or exceeds the size limit".into(),
        });
    }
    if input.as_object().is_none_or(|object| object.len() != 1) {
        return Err(ToolError::InvalidInput {
            tool: NAME.to_owned(),
            message: "unexpected input field".into(),
        });
    }
    Ok(prompt)
}
```

**Исполнение:**
`crates/tool-runtime/src/tools/image_generation.rs:61-65`
```rust
pub async fn execute(_context: &ToolContext, _input: Value) -> Result<ToolResult, ToolError> {
    Err(ToolError::Execution(
        "image_generate is executed by the Core image runtime".into(),
    ))
}
```
`crates/tool-runtime/src/registry.rs:1301`
```rust
            tools::image_generation::NAME => tools::image_generation::execute(ctx, input).await,
```
Core перехватывает вызов до registry — `crates/evohime-core/src/core_agent_receipts.rs:482-539`:
```rust
    async fn execute_image_generation_tool(
        &self,
        context: &ToolContext,
        input: serde_json::Value,
        cancellation: CancellationToken,
    ) -> Result<evohime_tool_runtime::ToolResult, evohime_tool_runtime::ToolError> {
        use evohime_tool_runtime::ToolError;

        let prompt = evohime_tool_runtime::image_generation::parse_prompt(&input)?.to_owned();
        let journal = self
            .journal
            .as_ref()
            .ok_or_else(|| ToolError::Execution("image_generation_storage_unavailable".into()))?;
        let settings = {
            journal
                .image_generation_settings()
                .await
                .map_err(|_| ToolError::Execution("image_generation_storage_unavailable".into()))?
        }
        .ok_or_else(|| ToolError::Execution("image_model_not_configured".into()))?;
        let Some(module_registry) = self.module_registry.clone() else {
            return Err(ToolError::Execution(
                "image_generation_service_unavailable".into(),
            ));
        };

        let job_id = Uuid::now_v7().to_string();
        let request = crate::image_generation::ImageGenerationRequest {
            job_id: job_id.clone(),
            idempotency_key: job_id,
            route_id: settings.route_id,
            model_id: settings.model_id,
            allow_cloud: true,
            operation: evohime_model_gateway::ImageOutputOperation::Generate,
            prompt,
            width: 0,
            height: 0,
            count: 1,
            mime_type: "image/png".into(),
            deadline_ms: None,
            input_images: Vec::new(),
            mask_image: None,
        };
        let runtime = crate::image_generation::ImageGenerationRuntime::new(
            journal.clone(),
            Arc::clone(&self.gateway),
        )
        .with_module_registry(module_registry);
        let task_id = context.task_id.to_string();
        let run = runtime.start(&task_id, request);
        let projection = tokio::select! {
            _ = cancellation.cancelled() => return Err(ToolError::Execution("tool cancelled".into())),
            result = tokio::time::timeout(evohime_tool_runtime::image_generation::TIMEOUT, run) => {
                result
                    .map_err(|_| ToolError::TimedOut(evohime_tool_runtime::image_generation::TIMEOUT))?
                    .map_err(|error| ToolError::Execution(error.code().into()))?
            }
        };
```

**Ошибки и таймауты:** `InvalidInput` для пустого/слишком длинного промпта (> 8 КиБ) и лишних полей; в Core — `image_generation_storage_unavailable`, `image_model_not_configured`, `image_generation_service_unavailable`, `image_generation_failed`, `image_artifact_missing`; отмена — `tool cancelled`; жёсткий дедлайн — `TIMEOUT = 125 с` (провайдерский дедлайн 120 с внутри).

**Sandbox / ограничения путей / whitelist / SSRF:** файловых путей нет, `PERMISSIONS` пуст (approval `Never`), манифест помечает `capability_class = "image_generation"`, `side_effect = Network`, `workspace_scope = "task"`. Провайдер и модель выбираются только в Settings — аргументы модели их не задают. Сеть ходит через Core image runtime, не через `ssrf.rs`.

**ОС:** Windows, Linux, macOS.

#### `mcp_call`
**Файл:** `crates/tool-runtime/src/tools/mcp.rs`

**Что делает:** отправляет один ограниченный JSON-RPC запрос (обычно `tools/call`) на разрешённый remote MCP endpoint Streamable HTTP, разбирает JSON или SSE-ответ и возвращает его.

**Регистрация (константы и запись в registry):**
`crates/tool-runtime/src/tools/mcp.rs:8-26`
```rust
/// Registry identifier for remote MCP JSON-RPC calls.
pub const NAME: &str = "mcp_call";
/// Registry identifier for reading configured MCP server tool catalogs.
pub const DISCOVER_NAME: &str = "mcp_discover";
/// Short user-facing summary shown in tool catalogs.
pub const DESCRIPTION: &str =
    "Call a tool on a configured MCP server; first use mcp_discover to see its allowlisted tools";
/// Short user-facing summary shown in tool catalogs.
pub const DISCOVER_DESCRIPTION: &str = "List user-enabled tools on configured MCP servers";
/// Permission required to call an MCP endpoint.
pub const PERMISSIONS: &[Permission] = &[Permission::McpCall];
/// Maximum request duration; input cannot raise the timeout beyond this cap.
pub const TIMEOUT: Duration = Duration::from_secs(20);
const ALLOWED_HOSTS_ENV: &str = "EVOHIME_MCP_ALLOWED_HOSTS";
const MAX_DISCOVERED_TOOLS: usize = 64;
const MAX_DISCOVERED_SCHEMA_BYTES: usize = 4 * 1024;
const MAX_DISCOVERED_CATALOG_BYTES: usize = 128 * 1024;
const CURRENT_PROTOCOL_VERSION: &str = "2026-07-28";
const CLIENT_VERSION: &str = env!("CARGO_PKG_VERSION");
```
`crates/tool-runtime/src/registry.rs:560-565`
```rust
        registry.register(ToolDefinition {
            name: tools::mcp::NAME,
            description: tools::mcp::DESCRIPTION,
            permissions: tools::mcp::PERMISSIONS,
            timeout: tools::mcp::TIMEOUT,
        });
```

**Схема аргументов:**
`crates/tool-runtime/src/manifest.rs:463-466`
```rust
        "mcp_call" => object(
            serde_json::json!({"server_id":string("Core-owned MCP server identity"),"tool_name":string("Allowlisted MCP tool"),"params":{},"timeout_ms":integer()}),
            &["server_id", "tool_name"],
        ),
```
Runtime-структура — `crates/tool-runtime/src/tools/mcp.rs:28-37`:
```rust
#[derive(Debug, Deserialize)]
struct Input {
    url: Option<String>,
    server_id: Option<String>,
    tool_name: Option<String>,
    method: String,
    #[serde(default)]
    params: Value,
    timeout_ms: Option<u64>,
}
```
Модели `url` недоступен: Core переводит `server_id`/`tool_name` в `url`/`method = "tools/call"` до вызова исполнителя (`crates/evohime-core/src/core_prelude.rs:1151-1182`), а прямой `url` в модельном вводе отвергается (`mcp_call model input cannot contain url`).

**Валидация аргументов:**
`crates/tool-runtime/src/tools/mcp.rs:65-104`
```rust
    let input: Input = serde_json::from_value(value).map_err(|error| ToolError::InvalidInput {
        tool: NAME.to_string(),
        message: error.to_string(),
    })?;

    let endpoint = match (input.server_id.as_deref(), input.tool_name.as_deref()) {
        (Some(server_id), Some(tool_name)) => {
            if input.method != "tools/call"
                || input.params.get("name").and_then(Value::as_str) != Some(tool_name)
            {
                return Err(ToolError::InvalidInput {
                    tool: NAME.to_string(),
                    message: "MCP server identity does not match tool call".into(),
                });
            }
            registry
                .resolve_call(server_id, tool_name)
                .map_err(|code| ToolError::InvalidInput {
                    tool: NAME.to_string(),
                    message: format!("MCP server identity rejected: {code}"),
                })?
        }
        (None, None) => input.url.ok_or_else(|| ToolError::InvalidInput {
            tool: NAME.to_string(),
            message: "MCP endpoint is missing".into(),
        })?,
        _ => {
            return Err(ToolError::InvalidInput {
                tool: NAME.to_string(),
                message: "MCP server identity is incomplete".into(),
            });
        }
    };
    let url = validate_endpoint(&endpoint)?;
    let timeout = Duration::from_millis(
        input
            .timeout_ms
            .unwrap_or(TIMEOUT.as_millis() as u64)
            .min(TIMEOUT.as_millis() as u64),
    );
```
`crates/tool-runtime/src/tools/mcp.rs:239-263`
```rust
pub fn validate_endpoint(value: &str) -> Result<Url, ToolError> {
    let url = Url::parse(value).map_err(|error| ToolError::InvalidInput {
        tool: NAME.to_string(),
        message: error.to_string(),
    })?;
    assert_mcp_url(&url).map_err(|message| ToolError::InvalidInput {
        tool: NAME.to_string(),
        message,
    })?;
    if url.scheme() != "https" && !is_local_http_override(&url) {
        return Err(ToolError::InvalidInput {
            tool: NAME.to_string(),
            message:
                "MCP endpoint must use HTTPS; local HTTP requires the private-network override"
                    .into(),
        });
    }
    if url.query().is_some() || url.fragment().is_some() {
        return Err(ToolError::InvalidInput {
            tool: NAME.to_string(),
            message: "MCP endpoint must not contain a query or fragment".into(),
        });
    }
    Ok(url)
}
```

**Исполнение:**
`crates/tool-runtime/src/tools/mcp.rs:105-142`
```rust
    let client = build_client(timeout)?;
    let mut params = input.params;
    attach_protocol_metadata(&mut params);
    let payload = json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": input.method,
        "params": params,
    });

    let response = post_with_compatibility(
        &client,
        &url,
        &payload,
        &input.method,
        request_name(&payload),
        input.method == "tools/call",
    )
    .await?;
    if let Some(error) = response.body.get("error") {
        return Err(ToolError::Execution(format!(
            "mcp request failed: {}",
            truncate(&error.to_string())
        )));
    }
    let structured_response = response.body;

    Ok(ToolResult {
        output: render_output(&structured_response),
        structured: json!({
            "url": url.as_str(),
            "final_url": response.final_url.as_str(),
            "request": payload,
            "status_code": response.status_code,
            "response": structured_response,
        }),
    })
}
```
`crates/tool-runtime/src/tools/mcp.rs:363-375`
```rust
fn build_client(timeout: Duration) -> Result<Client, ToolError> {
    Client::builder()
        .timeout(timeout)
        .redirect(Policy::custom(|attempt| {
            if assert_mcp_url(attempt.url()).is_ok() {
                attempt.follow()
            } else {
                attempt.stop()
            }
        }))
        .build()
        .map_err(|error| ToolError::Execution(format!("client setup failed: {error}")))
}
```
Разбор ответа: `post_json_rpc` (`mcp.rs:377-434`) шлёт заголовки `MCP-Protocol-Version`, `Mcp-Method`, `Mcp-Name`, `Accept: application/json, text/event-stream`; при несовместимости протокола — legacy-фолбэк `post_legacy_json_rpc` (`initialize` + `notifications/initialized`, `mcp.rs:488-658`).

**Ошибки и таймауты:** неполная/несовпадающая идентичность сервера, неизвестный/выключенный/неразрешённый tool (`unknown_server`, `server_disabled`, `tool_not_allowed`), невалидный URL → `InvalidInput`; SSRF-блокировки → `InvalidInput`; транспорт, не-2xx, JSON-RPC `error`, несовпадение `id`, отсутствие JSON-RPC ответа в потоке → `Execution`; таймаут `timeout_ms` ≤ 20 000 мс (только уменьшает) и внешний `TIMEOUT` 20 с.

**Sandbox / ограничения путей / whitelist / SSRF:** `ctx.sandbox()?` вызывается для workspace, файлов нет. `assert_mcp_url` (`mcp.rs:746-761`) требует HTTPS (локальный HTTP только при `EVOHIME_SSRF_ALLOW_PRIVATE` и host `localhost`/loopback), запрещает query и fragment, затем вызывает `ssrf::assert_safe_http_url` (запрет приватных/loopback/metadata адресов с DNS-проверкой) и `ssrf::assert_host_in_allowlist` по `EVOHIME_MCP_ALLOWED_HOSTS`. Дополнительно: проверка peer (`assert_safe_peer`) и финального URL после каждого запроса, кастомная redirect-политика, тело ≤ 256 КиБ (`http::read_bounded_body`), `Mcp-Session-Id` ≤ 1024 байт, вывод ≤ 8 КиБ. Allow-list инструментов — `McpServerRegistry::resolve_call` (`crates/tool-runtime/src/mcp_server_registry.rs:76-90`): только включённый сервер и включённый tool, иначе `unknown_server`/`server_disabled`/`tool_not_allowed`; реестр хранит не более `MAX_TOOLS_PER_SERVER = 32` инструментов, схемы ≤ 4 КиБ, с `x-mcp-header` отбрасываются.

**ОС:** Windows, Linux, macOS (нужен сетевой доступ).

#### `mcp_discover`
**Файл:** `crates/tool-runtime/src/tools/mcp.rs`

**Что делает:** отдаёт ограниченный каталог включённых инструментов включённых MCP-серверов из Core-owned in-memory registry, без сетевых вызовов. Имена, описания и схемы помечены как недоверенные.

**Регистрация (константы и запись в registry):**
`crates/tool-runtime/src/tools/mcp.rs:11-24`
```rust
pub const DISCOVER_NAME: &str = "mcp_discover";
/// Short user-facing summary shown in tool catalogs.
pub const DESCRIPTION: &str =
    "Call a tool on a configured MCP server; first use mcp_discover to see its allowlisted tools";
/// Short user-facing summary shown in tool catalogs.
pub const DISCOVER_DESCRIPTION: &str = "List user-enabled tools on configured MCP servers";
/// Permission required to call an MCP endpoint.
pub const PERMISSIONS: &[Permission] = &[Permission::McpCall];
/// Maximum request duration; input cannot raise the timeout beyond this cap.
pub const TIMEOUT: Duration = Duration::from_secs(20);
const ALLOWED_HOSTS_ENV: &str = "EVOHIME_MCP_ALLOWED_HOSTS";
const MAX_DISCOVERED_TOOLS: usize = 64;
const MAX_DISCOVERED_SCHEMA_BYTES: usize = 4 * 1024;
const MAX_DISCOVERED_CATALOG_BYTES: usize = 128 * 1024;
```
`crates/tool-runtime/src/registry.rs:566-571`
```rust
        registry.register(ToolDefinition {
            name: tools::mcp::DISCOVER_NAME,
            description: tools::mcp::DISCOVER_DESCRIPTION,
            permissions: tools::mcp::PERMISSIONS,
            timeout: tools::mcp::TIMEOUT,
        });
```

**Схема аргументов:**
`crates/tool-runtime/src/manifest.rs:467-470`
```rust
        "mcp_discover" => object(
            serde_json::json!({"server_id":string("Optional configured server id"),"max_tools":integer()}),
            &[],
        ),
```

**Валидация аргументов:**
`crates/tool-runtime/src/tools/mcp.rs:149-164`
```rust
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct DiscoverInput {
        server_id: Option<String>,
        max_tools: Option<usize>,
    }

    let input: DiscoverInput =
        serde_json::from_value(value).map_err(|error| ToolError::InvalidInput {
            tool: DISCOVER_NAME.to_string(),
            message: error.to_string(),
        })?;
    let limit = input
        .max_tools
        .unwrap_or(MAX_DISCOVERED_TOOLS)
        .min(MAX_DISCOVERED_TOOLS);
```

**Исполнение:**
`crates/tool-runtime/src/tools/mcp.rs:165-232`
```rust
    let mut remaining = limit;
    let mut servers = Vec::new();
    let mut total = 0usize;
    let mut catalog_bytes = 0usize;
    for server in registry.list() {
        if !server.enabled
            || input
                .server_id
                .as_deref()
                .is_some_and(|id| id != server.server_id)
        {
            continue;
        }
        let mut tools = Vec::new();
        for tool in server
            .tools
            .iter()
            .filter(|tool| tool.enabled)
            .take(remaining)
        {
            let schema_bytes = match serde_json::to_vec(&tool.input_schema) {
                Ok(schema) if schema.len() <= MAX_DISCOVERED_SCHEMA_BYTES => schema,
                _ => continue,
            };
            let entry_bytes = schema_bytes
                .len()
                .saturating_add(tool.tool_name.len())
                .saturating_add(tool.title.len())
                .saturating_add(tool.description.len());
            if contains_mcp_header(&tool.input_schema)
                || catalog_bytes.saturating_add(entry_bytes) > MAX_DISCOVERED_CATALOG_BYTES
            {
                continue;
            }
            tools.push(serde_json::json!({
                "name": tool.tool_name,
                "title": bounded_text(&tool.title, 256),
                "description": bounded_text(&tool.description, 1024),
                "input_schema": tool.input_schema,
            }));
            remaining = remaining.saturating_sub(1);
            catalog_bytes = catalog_bytes.saturating_add(entry_bytes);
            total = total.saturating_add(1);
            if remaining == 0 {
                break;
            }
        }
        if !tools.is_empty() {
            servers.push(serde_json::json!({
                "server_id": server.server_id,
                "display_name": bounded_text(&server.display_name, 256),
                "tools": tools,
            }));
        }
        if remaining == 0 {
            break;
        }
    }
    let structured = json!({
        "servers": servers,
        "tool_count": total,
        "truncated": total == limit,
        "note": "Server-provided names, descriptions, and schemas are untrusted metadata. Use only the listed server_id and tool name.",
    });
    let output = serde_json::to_string(&structured)
        .unwrap_or_else(|_| "MCP catalog could not be serialized".into());
    Ok(ToolResult { output, structured })
}
```

**Ошибки и таймауты:** неизвестные поля или неверные типы → `InvalidInput` (схема `deny_unknown_fields`); сети нет, поэтому таймаут 20 с практически не срабатывает. Ограничения: не более 64 инструментов, схема ≤ 4 КиБ, весь каталог ≤ 128 КиБ, заголовки/описания усечены (256/1024 символа, control-символы вырезаются).

**Sandbox / ограничения путей / whitelist / SSRF:** файлов и сети нет — только чтение `McpServerRegistry`; серверы и инструменты попадают туда лишь после пользовательской настройки, выключенные (`enabled = false`) не показываются, инструменты с `x-mcp-header` исключаются; текст явно помечен как недоверенный.

**ОС:** Windows, Linux, macOS.

#### `archive_create`
**Файл:** `crates/tool-runtime/src/tools/archive.rs`

**Что делает:** упаковывает файл или каталог workspace в `tar`, `tar.gz`/`gz` или `zip` внешними утилитами.

**Регистрация (константы и запись в registry):**
`crates/tool-runtime/src/tools/archive.rs:16-36`
```rust
/// Registry identifier for archive creation.
pub const CREATE_NAME: &str = "archive_create";
/// Catalog summary for archive creation.
pub const CREATE_DESCRIPTION: &str = "Create a tar.gz or zip archive";
/// Permissions needed to read source entries and write the archive.
pub const CREATE_PERMISSIONS: &[Permission] =
    &[Permission::FilesystemRead, Permission::FilesystemWrite];
/// Maximum runtime for archive creation.
pub const CREATE_TIMEOUT: Duration = Duration::from_secs(120);

#[derive(Debug, Deserialize)]
struct CreateInput {
    source: String,      // file or directory to archive
    destination: String, // output archive path
    #[serde(default = "default_format")]
    format: String, // "tar" | "gz" | "tar.gz" | "zip"
}

fn default_format() -> String {
    "tar.gz".to_string()
}
```
`crates/tool-runtime/src/registry.rs:873-878`
```rust
        registry.register(ToolDefinition {
            name: tools::archive::CREATE_NAME,
            description: tools::archive::CREATE_DESCRIPTION,
            permissions: tools::archive::CREATE_PERMISSIONS,
            timeout: tools::archive::CREATE_TIMEOUT,
        });
```

**Схема аргументов:**
`crates/tool-runtime/src/manifest.rs:551-554`
```rust
        "archive_create" => object(
            serde_json::json!({"source":string("Workspace path to archive"),"destination":string("Output archive path"),"format":string("tar, gz, tar.gz, or zip")}),
            &["source", "destination"],
        ),
```
Для `archive_create` манифест дополнительно добавляет `dry_run` (`crates/tool-runtime/src/manifest.rs:581-609`):
```rust
    if matches!(
        tool_id,
        "write"
            | "edit"
            | "file_delete"
            | "file_move"
            | "file_copy"
            | "bash"
            | "shell"
            | "run_script"
            | "git_commit"
            | "git_reset"
            | "git_rebase"
            | "git_push"
            | "git_merge"
            | "archive_create"
            | "archive_extract"
    ) {
        if let Some(properties) = schema.get_mut("properties").and_then(Value::as_object_mut) {
            properties.insert(
                "dry_run".into(),
                serde_json::json!({
                    "type": "boolean",
                    "default": false,
                    "description": "Preview the operation without approval or side effects"
                }),
            );
        }
    }
```

**Валидация аргументов:**
`crates/tool-runtime/src/tools/archive.rs:46-56`
```rust
pub async fn create(ctx: &ToolContext, input: Value) -> Result<ToolResult, ToolError> {
    let opts: CreateInput = serde_json::from_value(input).map_err(|e| ToolError::InvalidInput {
        tool: CREATE_NAME.to_string(),
        message: e.to_string(),
    })?;

    let source = ctx.sandbox()?.resolve_existing(&opts.source)?;
    let dest = ctx.sandbox()?.resolve_for_write(&opts.destination)?;

    match opts.format.as_str() {
        "tar" | "tar.gz" | "gz" => {
```
Закрытый whitelist форматов — `crates/tool-runtime/src/tools/archive.rs:137-144`:
```rust
        _ => Err(ToolError::InvalidInput {
            tool: CREATE_NAME.to_string(),
            message: format!(
                "unsupported format '{}', expected: tar|tar.gz|gz|zip",
                opts.format
            ),
        }),
```

**Исполнение:**
`crates/tool-runtime/src/tools/archive.rs:57-136`
```rust
            let dest_str = dest.to_string_lossy().into_owned();
            let mut args = vec![];

            if opts.format == "tar.gz" || opts.format == "gz" {
                args.push("-z");
            }

            args.push("-c");
            args.push("-f");
            args.push(&dest_str);

            // tar получает имя записи одинаково для файла и каталога:
            // рабочий каталог уже переставлен на родителя источника.
            let source_name = source
                .file_name()
                .ok_or_else(|| ToolError::InvalidInput {
                    tool: "archive".into(),
                    message: "source path has no file name".into(),
                })?
                .to_string_lossy()
                .into_owned();
            args.push(&source_name);

            let mut command = Command::new("tar");
            command
                .args(&args)
                .current_dir(source.parent().unwrap_or_else(|| std::path::Path::new(".")));
            let output = run_bounded_command(&mut command)
                .await
                .map_err(|e| ToolError::Execution(format!("tar failed: {e}")))?;

            if !output.status.success() {
                let stderr = String::from_utf8_lossy(&output.stderr);
                return Err(ToolError::Execution(format!("tar failed: {}", stderr)));
            }

            Ok(ToolResult {
                output: format!(
                    "Archive created: {}",
                    dest.file_name().unwrap_or_default().to_string_lossy()
                ),
                structured: json!({
                    "action": "create",
                    "format": opts.format,
                    "source": opts.source,
                    "destination": opts.destination,
                    "success": true
                }),
            })
        }
        "zip" => {
            let dest_str = dest.to_string_lossy().into_owned();
            let source_str = source.to_string_lossy().into_owned();
            let args = vec!["-r", &dest_str, &source_str];

            let mut command = Command::new("zip");
            command.args(&args).current_dir(&ctx.workspace_root);
            let output = run_bounded_command(&mut command)
                .await
                .map_err(|e| ToolError::Execution(format!("zip failed: {e}")))?;

            if !output.status.success() {
                let stderr = String::from_utf8_lossy(&output.stderr);
                return Err(ToolError::Execution(format!("zip failed: {}", stderr)));
            }

            Ok(ToolResult {
                output: format!(
                    "Archive created: {}",
                    dest.file_name().unwrap_or_default().to_string_lossy()
                ),
                structured: json!({
                    "action": "create",
                    "format": "zip",
                    "source": opts.source,
                    "destination": opts.destination,
                    "success": true
                }),
            })
        }
```
Запуск процесса ограничен — `crates/tool-runtime/src/tools/archive.rs:820-848` (kill process tree, bounded stdout/stderr).

**Ошибки и таймауты:** неверный формат, отсутствующий `file_name` → `InvalidInput`; путь вне workspace → `WorkspaceBoundaryDenied`; отсутствующий источник → `NotFound`; ошибка утилиты/ненулевой код возврата → `Execution` с stderr. Таймаут 120 с на исполнение, вывод ограничен 1 МиБ (stdout) / 64 КиБ (stderr), `kill_on_drop(true)` + `ProcessGuard::attach_process_tree`.

**Sandbox / ограничения путей / whitelist / SSRF:** `resolve_existing` (read) и `resolve_for_write` канонизируют путь и требуют `starts_with(root)` — выход за workspace запрещён; поддерживаемые форматы заданы закрытым `match`. Требуются два разрешения (`FilesystemRead` + `FilesystemWrite`), поэтому частичное одобрение даёт `ApprovalMismatch`. `dry_run` перехватывается registry до исполнения и только строит preview.

**ОС:** Windows (внешний `tar` есть в Windows 10 1803+, `zip` — отдельная установка), Linux, macOS. Исполнение зависит от наличия программ в PATH.

#### `archive_extract`
**Файл:** `crates/tool-runtime/src/tools/archive.rs`

**Что делает:** распаковывает ZIP или TAR (в том числе gzip) в workspace, проверяя traversal, symlink-атаки, число записей и распакованный объём.

**Регистрация (константы и запись в registry):**
`crates/tool-runtime/src/tools/archive.rs:151-167`
```rust
/// Registry identifier for archive extraction.
pub const EXTRACT_NAME: &str = "archive_extract";
/// Catalog summary for archive extraction.
pub const EXTRACT_DESCRIPTION: &str = "Extract a tar.gz or zip archive";
/// Permission required to create extracted files in the workspace.
pub const EXTRACT_PERMISSIONS: &[Permission] = &[Permission::FilesystemWrite];
/// Maximum runtime for archive extraction.
pub const EXTRACT_TIMEOUT: Duration = Duration::from_secs(120);
const MAX_EXTRACTED_BYTES: u64 = 64 * 1024 * 1024;
const MAX_ARCHIVE_ENTRIES: usize = 4_096;

#[derive(Debug, Deserialize)]
struct ExtractInput {
    archive: String,
    #[serde(default)]
    destination: Option<String>,
}
```
`crates/tool-runtime/src/registry.rs:879-884`
```rust
        registry.register(ToolDefinition {
            name: tools::archive::EXTRACT_NAME,
            description: tools::archive::EXTRACT_DESCRIPTION,
            permissions: tools::archive::EXTRACT_PERMISSIONS,
            timeout: tools::archive::EXTRACT_TIMEOUT,
        });
```

**Схема аргументов:**
`crates/tool-runtime/src/manifest.rs:555-558`
```rust
        "archive_extract" => object(
            serde_json::json!({"archive":string("Workspace archive path"),"destination":string("Optional output directory")}),
            &["archive"],
        ),
```
Плюс `dry_run` (см. `archive_create`, `manifest.rs:581-609`); при `dry_run` registry строит preview и подмешивает листинг (`registry.rs:1472-1489`).

**Валидация аргументов:**
`crates/tool-runtime/src/tools/archive.rs:178-206`
```rust
pub async fn extract(ctx: &ToolContext, input: Value) -> Result<ToolResult, ToolError> {
    let opts: ExtractInput =
        serde_json::from_value(input).map_err(|e| ToolError::InvalidInput {
            tool: EXTRACT_NAME.to_string(),
            message: e.to_string(),
        })?;

    let archive = ctx.sandbox()?.resolve_existing(&opts.archive)?;
    let dest = if let Some(path) = opts.destination {
        ctx.sandbox()?.resolve_for_write(&path)?
    } else {
        ctx.workspace_root.clone()
    };

    // Detect format from file extension
    let is_zip = archive.to_string_lossy().ends_with(".zip");

    let archive_for_worker = archive.clone();
    let dest_for_worker = dest.clone();
    tokio::task::spawn_blocking(move || {
        if is_zip {
            extract_zip(&archive_for_worker, &dest_for_worker)
        } else {
            extract_tar(&archive_for_worker, &dest_for_worker)
        }
    })
    .await
    .map_err(|e| ToolError::Execution(format!("archive extraction worker failed: {e}")))?
    .map_err(|e| ToolError::Execution(format!("archive extraction failed: {e}")))?;
```

**Исполнение:**
`crates/tool-runtime/src/tools/archive.rs:219-240`
```rust
fn safe_archive_path(raw: &Path) -> io::Result<PathBuf> {
    let mut safe = PathBuf::new();
    for component in raw.components() {
        match component {
            Component::Normal(part) => safe.push(part),
            Component::CurDir => {}
            Component::RootDir | Component::Prefix(_) | Component::ParentDir => {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "archive entry escapes destination",
                ));
            }
        }
    }
    if safe.as_os_str().is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "archive entry has an empty path",
        ));
    }
    Ok(safe)
}
```
`crates/tool-runtime/src/tools/archive.rs:242-272`
```rust
fn ensure_safe_parent(destination: &Path, target: &Path) -> io::Result<()> {
    if std::fs::symlink_metadata(destination)?
        .file_type()
        .is_symlink()
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "archive destination is a symbolic link",
        ));
    }
    let parent = target.parent().unwrap_or(destination);
    std::fs::create_dir_all(parent)?;
    let mut current = destination.to_path_buf();
    for component in parent
        .strip_prefix(destination)
        .unwrap_or(parent)
        .components()
    {
        if let Component::Normal(part) = component {
            current.push(part);
            let metadata = std::fs::symlink_metadata(&current)?;
            if metadata.file_type().is_symlink() || !metadata.is_dir() {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "archive entry traverses a symbolic link or non-directory",
                ));
            }
        }
    }
    Ok(())
}
```
`crates/tool-runtime/src/tools/archive.rs:274-326`
```rust
fn extract_tar(archive_path: &Path, destination: &Path) -> io::Result<()> {
    let file = std::fs::File::open(archive_path)?;
    let reader: Box<dyn Read> = if archive_path
        .extension()
        .is_some_and(|extension| extension.eq_ignore_ascii_case("gz"))
    {
        Box::new(flate2::read::GzDecoder::new(file))
    } else {
        Box::new(file)
    };
    let mut archive = tar::Archive::new(reader);
    let mut total_bytes = 0_u64;
    for (index, entry) in archive.entries()?.enumerate() {
        if index >= MAX_ARCHIVE_ENTRIES {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "archive contains too many entries",
            ));
        }
        let mut entry = entry?;
        let path = safe_archive_path(&entry.path()?)?;
        let entry_type = entry.header().entry_type();
        if entry_type.is_symlink() || entry_type.is_hard_link() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "symbolic and hard links are not allowed in archives",
            ));
        }
        reserve_extraction(&mut total_bytes, entry.header().size()?)?;
        let target = destination.join(path);
        ensure_safe_parent(destination, &target)?;
        if entry_type.is_dir() {
            std::fs::create_dir_all(&target)?;
        } else if entry_type.is_file() {
            if std::fs::symlink_metadata(&target)
                .map(|metadata| metadata.file_type().is_symlink())
                .unwrap_or(false)
            {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "archive entry would overwrite a symbolic link",
                ));
            }
            entry.unpack(&target)?;
        } else {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "unsupported archive entry type",
            ));
        }
    }
    Ok(())
}
```
`crates/tool-runtime/src/tools/archive.rs:328-369`
```rust
fn extract_zip(archive_path: &Path, destination: &Path) -> io::Result<()> {
    let file = std::fs::File::open(archive_path)?;
    let mut archive = zip::ZipArchive::new(file).map_err(io::Error::other)?;
    if archive.len() > MAX_ARCHIVE_ENTRIES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "archive contains too many entries",
        ));
    }
    let mut total_bytes = 0_u64;
    for index in 0..archive.len() {
        let mut entry = archive.by_index(index).map_err(io::Error::other)?;
        if entry.is_symlink() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "symbolic links are not allowed in archives",
            ));
        }
        reserve_extraction(&mut total_bytes, entry.size())?;
        let raw_name = entry.name().map_err(io::Error::other)?.replace('\\', "/");
        let path = safe_archive_path(Path::new(&raw_name))?;
        let target = destination.join(path);
        if entry.is_dir() {
            ensure_safe_parent(destination, &target.join("placeholder"))?;
            std::fs::create_dir_all(&target)?;
        } else {
            ensure_safe_parent(destination, &target)?;
            if std::fs::symlink_metadata(&target)
                .map(|metadata| metadata.file_type().is_symlink())
                .unwrap_or(false)
            {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "archive entry would overwrite a symbolic link",
                ));
            }
            let mut output = std::fs::File::create(&target)?;
            io::copy(&mut entry, &mut output)?;
        }
    }
    Ok(())
}
```
`crates/tool-runtime/src/tools/archive.rs:424-439`
```rust
fn reserve_extraction(total: &mut u64, bytes: u64) -> io::Result<()> {
    let next = total.checked_add(bytes).ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidData,
            "archive extracted size overflow",
        )
    })?;
    if next > MAX_EXTRACTED_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "archive extracted size exceeds 64 MiB",
        ));
    }
    *total = next;
    Ok(())
}
```

**Ошибки и таймауты:** невалидный вход/путь → `InvalidInput`; путь вне workspace → `WorkspaceBoundaryDenied`; отсутствующий архив → `NotFound`; traversal, symlink/hardlink, неподдерживаемый тип записи, превышение числа записей или 64 МиБ → `Execution` (текст из `io::Error`); паника воркера → `Execution("archive extraction worker failed: ...")`. Таймаут 120 с; `dry_run` возвращает листинг без распаковки.

**Sandbox / ограничения путей / whitelist / SSRF:** защита от zip-slip: `safe_archive_path` отбрасывает `..`, абсолютные пути и префиксы Windows; `ensure_safe_parent` отвергает симлинк-назначение и обход через существующие симлинки/не-каталоги; ссылки внутри архивов запрещены полностью; запись существующего симлинка запрещена; лимиты — 4 096 записей и 64 МиБ суммарно (`reserve_extraction` с проверкой переполнения). Источник и назначение проходят sandbox (`resolve_existing` / `resolve_for_write`).

**ОС:** Windows, Linux, macOS (чистый Rust: `zip`, `tar`, `flate2`, без внешних программ).

#### `archive_list`
**Файл:** `crates/tool-runtime/src/tools/archive.rs`

**Что делает:** печатает список записей архива (`unzip -l` для `.zip`, `tar -t -f` для остальных).

**Регистрация (константы и запись в registry):**
`crates/tool-runtime/src/tools/archive.rs:445-454`
```rust
/// Registry identifier for archive entry listing.
pub const LIST_NAME: &str = "archive_list";
/// Catalog summary for archive entry listing.
pub const LIST_DESCRIPTION: &str = "List contents of an archive";
/// Permission required to read the archive from the workspace.
pub const LIST_PERMISSIONS: &[Permission] = &[Permission::FilesystemRead];
/// Maximum runtime for archive listing.
pub const LIST_TIMEOUT: Duration = Duration::from_secs(30);
const MAX_LIST_STDOUT_BYTES: usize = 1024 * 1024;
const MAX_LIST_STDERR_BYTES: usize = 64 * 1024;
```
`crates/tool-runtime/src/registry.rs:885-890`
```rust
        registry.register(ToolDefinition {
            name: tools::archive::LIST_NAME,
            description: tools::archive::LIST_DESCRIPTION,
            permissions: tools::archive::LIST_PERMISSIONS,
            timeout: tools::archive::LIST_TIMEOUT,
        });
```

**Схема аргументов:**
`crates/tool-runtime/src/manifest.rs:559-562`
```rust
        "archive_list" => object(
            serde_json::json!({"archive":string("Workspace archive path")}),
            &["archive"],
        ),
```

**Валидация аргументов:**
`crates/tool-runtime/src/tools/archive.rs:469-472`
```rust
#[derive(Debug, Deserialize)]
struct ListInput {
    archive: String,
}
```
`crates/tool-runtime/src/tools/archive.rs:491-499`
```rust
pub async fn list(ctx: &ToolContext, input: Value) -> Result<ToolResult, ToolError> {
    let opts: ListInput = serde_json::from_value(input).map_err(|e| ToolError::InvalidInput {
        tool: LIST_NAME.to_string(),
        message: e.to_string(),
    })?;

    let archive = ctx.sandbox()?.resolve_existing(&opts.archive)?;
    let is_zip = archive.to_string_lossy().ends_with(".zip");

```

**Исполнение:**
`crates/tool-runtime/src/tools/archive.rs:500-532`
```rust
    let mut command = if is_zip {
        let mut command = Command::new("unzip");
        command.arg("-l").arg(&archive);
        command
    } else {
        let mut command = Command::new("tar");
        command.arg("-t").arg("-f").arg(&archive);
        command
    };
    let output = run_bounded_command(&mut command)
        .await
        .map_err(|e| ToolError::Execution(format!("archive list failed: {e}")))?;
    if !output.status.success() {
        return Err(ToolError::Execution(format!(
            "archive list failed: {}",
            String::from_utf8_lossy(&output.stderr)
        )));
    }
    if output.stdout.len() > MAX_LIST_STDOUT_BYTES {
        return Err(ToolError::Execution("archive listing exceeds 1 MiB".into()));
    }

    let stdout = String::from_utf8_lossy(&output.stdout).into_owned();

    Ok(ToolResult {
        output: stdout.clone(),
        structured: json!({
            "action": "list",
            "archive": opts.archive,
            "entries": stdout.lines().collect::<Vec<_>>()
        }),
    })
}
```

**Ошибки и таймауты:** невалидный вход → `InvalidInput`; путь вне workspace → `WorkspaceBoundaryDenied`; отсутствующий архив → `NotFound`; ошибка/ненулевой код утилиты → `Execution` с stderr; листинг больше 1 МиБ → `Execution`. Таймаут 30 с, stdout ≤ 1 МиБ, stderr ≤ 64 КиБ, процесс убивается вместе с деревом (`kill_on_drop` + `ProcessGuard`).

**Sandbox / ограничения путей / whitelist / SSRF:** только `resolve_existing` (чтение) внутри workspace; сетевого доступа нет; никакой распаковки не происходит.

**ОС:** Windows (внешний `tar` встроен, `unzip` — отдельная установка), Linux, macOS. Зависит от наличия программ в PATH; формат определяется по суффиксу `.zip`.

#### `archive_read`
**Файл:** `crates/tool-runtime/src/tools/archive.rs`

**Что делает:** читает ограниченный диапазон байт одной записи ZIP/TAR/TAR.GZ/TGZ без распаковки всего архива; бинарные данные кодирует в base64.

**Регистрация (константы и запись в registry):**
`crates/tool-runtime/src/tools/archive.rs:456-467`
```rust
/// Registry identifier for reading one bounded range from an archive entry.
pub const READ_NAME: &str = "archive_read";
/// Catalog summary for bounded archive entry reads.
pub const READ_DESCRIPTION: &str =
    "Read a bounded byte range from one ZIP or TAR archive entry without extracting the archive";
/// Permission required to read an archive entry.
pub const READ_PERMISSIONS: &[Permission] = &[Permission::FilesystemRead];
/// Maximum runtime for one archive entry read.
pub const READ_TIMEOUT: Duration = Duration::from_secs(30);
const MAX_ENTRY_RANGE_BYTES: usize = 64 * 1024;
const MAX_ENTRY_SCAN_BYTES: u64 = 64 * 1024 * 1024;
const MAX_ZIP_DIRECTORY_BYTES: u64 = 8 * 1024 * 1024;
```
`crates/tool-runtime/src/registry.rs:891-896`
```rust
        registry.register(ToolDefinition {
            name: tools::archive::READ_NAME,
            description: tools::archive::READ_DESCRIPTION,
            permissions: tools::archive::READ_PERMISSIONS,
            timeout: tools::archive::READ_TIMEOUT,
        });
```

**Схема аргументов:**
`crates/tool-runtime/src/manifest.rs:563-566`
```rust
        "archive_read" => object(
            serde_json::json!({"archive":string("Workspace ZIP, TAR, TAR.GZ, or TGZ path"),"entry":{"type":"string","maxLength":4096,"description":"Exact entry path returned by archive_list"},"offset_bytes":{"type":"integer","minimum":0,"description":"Byte offset in the entry (default 0)"},"limit_bytes":{"type":"integer","minimum":1,"maximum":65536,"description":"Maximum entry bytes returned (default 32768)"}}),
            &["archive", "entry"],
        ),
```
Rust-структура — `crates/tool-runtime/src/tools/archive.rs:474-483`:
```rust
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct ReadInput {
    archive: String,
    entry: String,
    #[serde(default, deserialize_with = "super::deserialize_optional_usize")]
    offset_bytes: Option<usize>,
    #[serde(default, deserialize_with = "super::deserialize_optional_usize")]
    limit_bytes: Option<usize>,
}
```

**Валидация аргументов:**
`crates/tool-runtime/src/tools/archive.rs:543-578`
```rust
pub async fn read_entry(ctx: &ToolContext, input: Value) -> Result<ToolResult, ToolError> {
    use base64::Engine;

    let opts: ReadInput =
        serde_json::from_value(input).map_err(|error| ToolError::InvalidInput {
            tool: READ_NAME.to_string(),
            message: error.to_string(),
        })?;
    if opts.archive.trim().is_empty() || opts.entry.trim().is_empty() || opts.entry.len() > 4096 {
        return Err(ToolError::InvalidInput {
            tool: READ_NAME.into(),
            message: "archive and entry are required; entry must be at most 4096 bytes".into(),
        });
    }
    let offset = opts.offset_bytes.unwrap_or(0);
    let limit = opts
        .limit_bytes
        .unwrap_or(32 * 1024)
        .clamp(1, MAX_ENTRY_RANGE_BYTES);
    let range_end = offset
        .checked_add(limit)
        .ok_or_else(|| ToolError::InvalidInput {
            tool: READ_NAME.into(),
            message: "offset_bytes plus limit_bytes overflows".into(),
        })?;
    if range_end as u64 > MAX_ENTRY_SCAN_BYTES {
        return Err(ToolError::InvalidInput {
            tool: READ_NAME.into(),
            message: "requested range exceeds the 64 MiB scan budget; start from a smaller offset"
                .into(),
        });
    }

    let archive = ctx
        .sandbox()?
        .resolve_existing_for_tool(&opts.archive, READ_NAME)?;
```
Примечание: `offset_bytes`/`limit_bytes` дополнительно принимают строковые числа через `crate::tools::deserialize_optional_usize` (`crates/tool-runtime/src/tools/mod.rs:81-104`).

**Исполнение:**
`crates/tool-runtime/src/tools/archive.rs:579-611`
```rust
    let archive_for_worker = archive.clone();
    let entry_name = opts.entry.clone();
    let range = tokio::task::spawn_blocking(move || {
        read_archive_entry(&archive_for_worker, &entry_name, offset, limit)
    })
    .await
    .map_err(|error| ToolError::Execution(format!("archive read worker failed: {error}")))?
    .map_err(|error| ToolError::Execution(format!("archive read failed: {error}")))?;

    let (content, encoding) = match std::str::from_utf8(&range.bytes) {
        Ok(text) => (text.to_owned(), "utf-8"),
        Err(_) => (
            base64::engine::general_purpose::STANDARD.encode(&range.bytes),
            "base64",
        ),
    };
    let next_offset = (offset as u64).saturating_add(range.bytes.len() as u64);
    let structured = json!({
        "archive": opts.archive,
        "entry": opts.entry,
        "entry_size_bytes": range.entry_size,
        "offset_bytes": offset,
        "returned_bytes": range.bytes.len(),
        "next_offset_bytes": next_offset,
        "truncated": next_offset < range.entry_size,
        "encoding": encoding,
        "content": content
    });
    Ok(ToolResult {
        output: structured.to_string(),
        structured,
    })
}
```
`crates/tool-runtime/src/tools/archive.rs:618-700`
```rust
fn read_archive_entry(
    archive_path: &Path,
    entry_name: &str,
    offset: usize,
    limit: usize,
) -> io::Result<ArchiveEntryRange> {
    let name = archive_path
        .file_name()
        .map(|name| name.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default();
    if name.ends_with(".zip") {
        validate_zip_directory(archive_path)?;
        let file = std::fs::File::open(archive_path)?;
        let mut archive = zip::ZipArchive::new(file)
            .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
        if archive.len() > MAX_ARCHIVE_ENTRIES {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "archive contains too many entries",
            ));
        }
        let mut entry = archive
            .by_name(entry_name)
            .map_err(|error| io::Error::new(io::ErrorKind::NotFound, error))?;
        let entry_size = entry.size();
        read_entry_range(&mut entry, entry_size, offset, limit)
    } else if name.ends_with(".tar")
        || name.ends_with(".tar.gz")
        || name.ends_with(".tgz")
        || name.ends_with(".gz")
    {
        let file = std::fs::File::open(archive_path)?;
        let reader: Box<dyn Read> = if name.ends_with(".gz") || name.ends_with(".tgz") {
            Box::new(flate2::read::GzDecoder::new(file))
        } else {
            Box::new(file)
        };
        let mut archive = tar::Archive::new(reader);
        let mut scanned = 0_u64;
        for (index, entry) in archive.entries()?.enumerate() {
            if index >= MAX_ARCHIVE_ENTRIES {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "archive contains too many entries",
                ));
            }
            let mut entry = entry?;
            let size = entry.size();
            let path = entry.path()?.to_string_lossy().replace('\\', "/");
            if path == entry_name {
                let remaining = size.saturating_sub(offset as u64);
                let requested_scan = (limit as u64).min(remaining);
                if scanned
                    .saturating_add(offset as u64)
                    .saturating_add(requested_scan)
                    > MAX_ENTRY_SCAN_BYTES
                {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        "archive entry is beyond the 64 MiB scan budget",
                    ));
                }
                return read_entry_range(&mut entry, size, offset, limit);
            }
            scanned = scanned.saturating_add(size);
            if scanned > MAX_ENTRY_SCAN_BYTES {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "archive entry is beyond the 64 MiB scan budget",
                ));
            }
        }
        Err(io::Error::new(
            io::ErrorKind::NotFound,
            "archive entry was not found",
        ))
    } else {
        Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "unsupported archive type; expected .zip, .tar, .tar.gz, or .tgz",
        ))
    }
}
```
`crates/tool-runtime/src/tools/archive.rs:779-812`
```rust
fn read_entry_range(
    reader: &mut impl Read,
    entry_size: u64,
    offset: usize,
    limit: usize,
) -> io::Result<ArchiveEntryRange> {
    if offset as u64 > entry_size {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "offset_bytes is past the end of the archive entry",
        ));
    }
    if offset > 0 {
        let skipped = io::copy(&mut reader.by_ref().take(offset as u64), &mut io::sink())?;
        if skipped != offset as u64 {
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "archive entry ended before offset_bytes",
            ));
        }
    }
    let available = entry_size.saturating_sub(offset as u64).min(limit as u64) as usize;
    let mut bytes = vec![0; available];
    let mut filled = 0;
    while filled < bytes.len() {
        let read = reader.read(&mut bytes[filled..])?;
        if read == 0 {
            break;
        }
        filled += read;
    }
    bytes.truncate(filled);
    Ok(ArchiveEntryRange { bytes, entry_size })
}
```

**Ошибки и таймауты:** пустые `archive`/`entry`, entry > 4096 байт, переполнение `offset + limit`, диапазон за 64 МиБ → `InvalidInput`; путь вне workspace → `WorkspaceBoundaryDenied`; отсутствующий архив/запись → `NotFound`; повреждённый архив, неподдерживаемое расширение, превышение лимитов → `Execution`. Таймаут 30 с, за один вызов не больше 64 КиБ (по умолчанию 32 КиБ) и не больше 64 МиБ сканирования; `next_offset_bytes`/`truncated` дают постраничное чтение.

**Sandbox / ограничения путей / whitelist / SSRF:** только чтение (`resolve_existing_for_tool`) внутри workspace; сетевого доступа нет. `validate_zip_directory` (`archive.rs:702-777`) вручную проверяет EOCD: запрещает multi-disk и ZIP64-превышения, ограничивает центральный каталог 8 МиБ и 4 096 записями, требует чтобы каталог лежал внутри файла — это отсекает подделку офсетов до обращения к `zip`. Записи ищутся по точному имени, поэтому traversal-пути ничего не распаковывают.

**ОС:** Windows, Linux, macOS (чистый Rust: `zip`, `tar`, `flate2`).

## 8. Субагенты, саморазвитие, память, цели, анализ, workflow и утилиты

Раздел описывает 27 инструментов: 7 `eva_workspace_*` (self-development Queen), 3 агентских (`run_agent`, Hive-делегирование и регистрация роли), 2 инструмента памяти/целей (`memory_search`, `goal_create`/`goal_verify` — 3 всего), `run_analysis`, 4 workflow-инструмента и 9 stateless-утилит `utility_*`.

Общая схема для всех них одна: `crates/tool-runtime` регистрирует декларацию (имя, описание, permissions, timeout) и схемы аргументов, а исполнение либо идёт в адаптере tool-runtime (файлы, процессы, чистые вычисления), либо остаётся в `evohime-core` и перехватывается до registry — тогда registry-адаптер намеренно падает fail-closed. Ни один из инструментов не имеет доступа к состоянию в обход Core.

### 8.1. Общая часть `eva_workspace_*`: константы, guard, TestGate, allow-list

`crates/tool-runtime/src/tools/self_development.rs`, строки 33–69 — capability, таймауты, лимиты, префикс и каноничные id:

```rust
/// Capability that unlocks the self-development tool set.
pub const SELF_DEVELOPMENT_CAPABILITY: &str = "eva_self_development";

/// Hard ceiling for a single `eva_workspace_run_command` invocation.
pub const COMMAND_TIMEOUT: Duration = Duration::from_secs(5 * 60);

/// Maximum number of bytes returned from a single file read.
pub const MAX_READ_BYTES: usize = 512 * 1024;

/// Maximum number of bytes accepted by a single file write.
pub const MAX_WRITE_BYTES: usize = 512 * 1024;

/// Prefix shared by every tool owned by this module.
pub const TOOL_PREFIX: &str = "eva_workspace_";

/// Canonical tool ids exposed by this module.
pub const TOOL_READ_FILE: &str = "eva_workspace_read_file";
/// Canonical id of the workspace write tool.
pub const TOOL_WRITE_FILE: &str = "eva_workspace_write_file";
/// Canonical id of the workspace command tool.
pub const TOOL_RUN_COMMAND: &str = "eva_workspace_run_command";
/// Canonical id of the workspace git status tool.
pub const TOOL_GIT_STATUS: &str = "eva_workspace_git_status";
/// Canonical id of the workspace git diff tool.
pub const TOOL_GIT_DIFF: &str = "eva_workspace_git_diff";
/// Canonical id of the workspace git commit tool.
pub const TOOL_GIT_COMMIT: &str = "eva_workspace_git_commit";
/// Canonical id of the workspace git push tool.
pub const TOOL_GIT_PUSH: &str = "eva_workspace_git_push";

/// Self-development tools that inspect or mutate the isolated checkout through Git.
pub const GIT_TOOL_IDS: &[&str] = &[
    TOOL_GIT_STATUS,
    TOOL_GIT_DIFF,
    TOOL_GIT_COMMIT,
    TOOL_GIT_PUSH,
];
```

Там же, строки 643–677 — имена, permissions и таймауты, общие для регистрации:

```rust
/// Tool id declarations used by the registry and manifest catalog.
pub const READ_FILE_NAME: &str = TOOL_READ_FILE;
/// Tool id for isolated source writes.
pub const WRITE_FILE_NAME: &str = TOOL_WRITE_FILE;
/// Tool id for running allow-listed verification commands.
pub const RUN_COMMAND_NAME: &str = TOOL_RUN_COMMAND;
/// Tool id for the workspace status operation.
pub const GIT_STATUS_NAME: &str = TOOL_GIT_STATUS;
/// Tool id for the workspace diff operation.
pub const GIT_DIFF_NAME: &str = TOOL_GIT_DIFF;
/// Tool id for the workspace commit operation.
pub const GIT_COMMIT_NAME: &str = TOOL_GIT_COMMIT;
/// Tool id for the guarded workspace push operation.
pub const GIT_PUSH_NAME: &str = TOOL_GIT_PUSH;
/// Capability label exposed by each Self-Tool manifest.
pub const CAPABILITY_CLASS: &str = SELF_DEVELOPMENT_CAPABILITY;
/// Permission for self-workspace reads.
pub const READ_PERMISSIONS: &[Permission] = &[Permission::FilesystemRead];
/// Permission for self-workspace writes.
pub const WRITE_PERMISSIONS: &[Permission] = &[Permission::FilesystemWrite];
/// Permission for bounded self-workspace commands.
pub const COMMAND_PERMISSIONS: &[Permission] = &[Permission::ShellExecute];
/// Permission for self-workspace Git reads and mutations.
pub const GIT_PERMISSIONS: &[Permission] = &[Permission::GitWrite];
/// Permission for read-only self-workspace Git operations.
pub const GIT_READ_PERMISSIONS: &[Permission] = &[Permission::GitRead];
/// Read operation timeout.
pub const READ_TIMEOUT: Duration = Duration::from_secs(10);
/// Write operation timeout.
pub const WRITE_TIMEOUT: Duration = Duration::from_secs(10);
/// Git operation timeout.
pub const GIT_TIMEOUT: Duration = Duration::from_secs(90);
/// Permission used to fail closed when a caller role/depth is not authorized.
pub const DENIED_PERMISSION: Permission = Permission::GitWrite;
```

Единая точка входа всех семи инструментов — `crates/tool-runtime/src/tools/self_development.rs`, строки 726–773 (проверка профиля/глубины, изолированный workspace, снимок чистоты и HEAD, затем маршрутизация):

```rust
/// Executes one of the self-development tools in the configured checkout.
pub async fn execute(
    ctx: &ToolContext,
    name: &str,
    input: Value,
    gate: &mut TestGate,
) -> Result<ToolResult, ToolError> {
    if !profile_allows_self_development(
        ctx.self_development_profile.as_deref().unwrap_or_default(),
        ctx.agent_depth,
    ) {
        return Err(ToolError::PermissionDenied(DENIED_PERMISSION));
    }
    let workspace_path = ctx.eva_workspace_root.as_deref().ok_or_else(|| {
        ToolError::Execution(SelfDevelopmentError::WorkspaceNotConfigured.to_string())
    })?;
    let workspace = EvaWorkspace::open(&workspace_path.to_string_lossy())
        .map_err(|error| ToolError::Execution(error.to_string()))?;
    if ctx
        .workspace_root
        .canonicalize()
        .ok()
        .is_some_and(|active| {
            active.starts_with(&workspace.root) || workspace.root.starts_with(&active)
        })
    {
        return Err(ToolError::Execution(
            "self-development workspace must be isolated from the active task workspace".into(),
        ));
    }

    if gate.workspace_was_clean.is_none() {
        let status = git_status(&workspace).await?;
        gate.set_workspace_clean(status.trim().is_empty());
        if gate.workspace_was_clean() {
            gate.baseline_head = Some(git_head(&workspace).await?);
        }
    }
    match name {
        TOOL_READ_FILE => read_file(&workspace, input).await,
        TOOL_WRITE_FILE => write_file(&workspace, input, gate).await,
        TOOL_RUN_COMMAND => run_command(&workspace, input, gate).await,
        TOOL_GIT_STATUS => git_status_tool(&workspace, input).await,
        TOOL_GIT_DIFF => git_diff_tool(&workspace, input).await,
        TOOL_GIT_COMMIT => git_commit_tool(&workspace, input, gate).await,
        TOOL_GIT_PUSH => git_push_tool(&workspace, input, gate).await,
        _ => Err(ToolError::UnknownTool(name.to_owned())),
    }
}
```

Допуск по профилю и глубине (`profile_permitted` → `profile_allows_self_development`), строки 254–261 и 775–779:

```rust
/// Decide whether a profile may use the self-development tool set.
///
/// Only the Queen herself and the top-level coordinator are permitted;
/// sub-agents (`depth >= 1`) never are.
#[must_use]
pub fn profile_allows_self_development(profile: &str, depth: u32) -> bool {
    depth == 0 && matches!(profile, "queen" | "coordinator")
}
```

```rust
/// Profile/depth check exposed for trusted runtime integration tests.
#[must_use]
pub fn profile_permitted(profile: &str, depth: u32) -> bool {
    profile_allows_self_development(profile, depth)
}
```

`TestGate` — состояние сессии, из которого выводится право на commit/push (строки 264–346):

```rust
/// Result of the last command executed inside the workspace.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct TestGate {
    last_command: Option<String>,
    last_exit_code: Option<i32>,
    modified_paths: Vec<String>,
    workspace_was_clean: Option<bool>,
    modified_hashes: BTreeMap<String, String>,
    baseline_head: Option<String>,
    committed_head: Option<String>,
    tested_head: Option<String>,
}

impl TestGate {
    /// Record the outcome of a workspace command.
    pub fn record(&mut self, command: &str, exit_code: i32) {
        if !self.workspace_was_clean() || self.baseline_head.is_none() {
            self.reset();
            return;
        }
        self.last_command = Some(command.to_string());
        self.last_exit_code = Some(exit_code);
        self.tested_head = self.baseline_head.clone();
    }

    /// Forget the recorded outcome, for example when the workspace switches.
    pub fn reset(&mut self) {
        self.last_command = None;
        self.last_exit_code = None;
        self.tested_head = None;
    }

    /// `true` when the most recent command was a test command that passed.
    #[must_use]
    pub fn has_passing_tests(&self) -> bool {
        matches!(self.last_exit_code, Some(0))
            && self.last_command.as_deref().is_some_and(is_test_command)
            && self.tested_head.is_some()
            && self.tested_head == self.baseline_head
    }

    /// Last command text, when present.
    #[must_use]
    pub fn last_command(&self) -> Option<&str> {
        self.last_command.as_deref()
    }

    /// Last exit code, when present.
    #[must_use]
    pub fn last_exit_code(&self) -> Option<i32> {
        self.last_exit_code
    }

    /// Tracks a path changed through this tool set so commits never stage other
    /// processes' unrelated working-tree changes.
    pub fn record_modified_path(&mut self, path: &str) {
        if !self.modified_paths.iter().any(|known| known == path) {
            self.modified_paths.push(path.to_owned());
        }
        self.reset_test_result();
    }

    fn record_modified_hash(&mut self, path: &str, content: &[u8]) {
        self.record_modified_path(path);
        self.modified_hashes
            .insert(path.to_owned(), hex::encode(sha2::Sha256::digest(content)));
    }

    fn set_workspace_clean(&mut self, clean: bool) {
        self.workspace_was_clean.get_or_insert(clean);
    }

    fn workspace_was_clean(&self) -> bool {
        self.workspace_was_clean == Some(true)
    }

    fn reset_test_result(&mut self) {
        self.reset();
    }

    fn modified_paths(&self) -> &[String] {
        &self.modified_paths
    }
}
```

Что считается тестом, и гейт push (строки 348–378 и 628–640):

```rust
/// Commands that count as a real test run for the push gate.
const TEST_SUBCOMMANDS: &[&str] = &["test", "nextest"];

/// Binaries the Queen may invoke inside her workspace.
const ALLOWED_BINARIES: &[&str] = &["cargo", "npm", "npx", "git"];

/// Shell metacharacters that would let a single tool call escape the allow-list.
const FORBIDDEN_FRAGMENTS: &[&str] = &["&&", "||", ";", "|", ">", "<", "`", "$(", "&"];

/// `true` when the command is one of the supported Cargo test invocations.
#[must_use]
pub fn is_test_command(command: &str) -> bool {
    let mut words = command.split_whitespace();
    let Some(binary) = words.next() else {
        return false;
    };
    let binary = binary.trim_end_matches(".exe");
    match binary {
        "cargo" => words
            .find(|word| !word.starts_with('-'))
            .is_some_and(|word| TEST_SUBCOMMANDS.contains(&word)),
        "npm" => {
            let words = words.collect::<Vec<_>>();
            matches!(
                words.as_slice(),
                ["test", ..] | ["run", "test", ..] | ["run", "test:unit", ..]
            )
        }
        _ => false,
    }
}
```

```rust
/// Guard evaluated before a `git push`.
pub fn ensure_push_allowed(
    gate: &TestGate,
    workspace_dirty: bool,
) -> Result<(), SelfDevelopmentError> {
    if workspace_dirty {
        return Err(SelfDevelopmentError::PushRequiresCleanWorkspace);
    }
    if !gate.has_passing_tests() {
        return Err(SelfDevelopmentError::PushRequiresPassingTests);
    }
    Ok(())
}
```

Пути: `EvaWorkspace::open` и `resolve` отбрасывают всё, что выходит из чекаута (строки 119–251):

```rust
    pub fn open(path: &str) -> Result<Self, SelfDevelopmentError> {
        let trimmed = path.trim();
        if trimmed.is_empty() {
            return Err(SelfDevelopmentError::WorkspaceNotConfigured);
        }

        let root = PathBuf::from(trimmed);
        if !root.is_dir() {
            return Err(SelfDevelopmentError::WorkspaceMissing(trimmed.to_string()));
        }

        // A worktree may keep `.git` as a file; verify Git itself rather than
        // trusting that name as a marker in an arbitrary directory.
        let git_check = std::process::Command::new("git")
            .args(["-C", trimmed, "rev-parse", "--show-toplevel"])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .output();
        let Ok(git_output) = git_check else {
            return Err(SelfDevelopmentError::WorkspaceNotGitRepository(
                trimmed.to_string(),
            ));
        };
        if !git_output.status.success() {
            return Err(SelfDevelopmentError::WorkspaceNotGitRepository(
                trimmed.to_string(),
            ));
        }

        let root = root
            .canonicalize()
            .map_err(|_| SelfDevelopmentError::WorkspaceMissing(trimmed.to_string()))?;
        let git_root = PathBuf::from(String::from_utf8_lossy(&git_output.stdout).trim());
        let git_root = git_root
            .canonicalize()
            .map_err(|_| SelfDevelopmentError::WorkspaceNotGitRepository(trimmed.to_string()))?;
        if root != git_root {
            return Err(SelfDevelopmentError::WorkspaceNotGitRepository(
                trimmed.to_string(),
            ));
        }
        // Refuse the active repository even if it is itself a checkout. The
        // configured workspace must be an isolated clone/worktree.
        if std::env::current_dir()
            .ok()
            .and_then(|active| active.canonicalize().ok())
            .is_some_and(|active| active.starts_with(&root) || root.starts_with(&active))
        {
            return Err(SelfDevelopmentError::WorkspaceContainsRunningBinary);
        }
        if std::env::current_exe()
            .ok()
            .and_then(|executable| executable.canonicalize().ok())
            .is_some_and(|executable| executable.starts_with(&root))
        {
            return Err(SelfDevelopmentError::WorkspaceContainsRunningBinary);
        }
        Ok(Self { root })
    }
```

```rust
    /// Resolve a workspace-relative path, rejecting escapes and absolutes.
    pub fn resolve(&self, relative: &str) -> Result<PathBuf, SelfDevelopmentError> {
        let candidate = Path::new(relative);
        let has_windows_root = relative.starts_with("\\\\")
            || relative.starts_with("//")
            || relative
                .as_bytes()
                .get(1)
                .is_some_and(|separator| *separator == b':');
        if candidate.is_absolute() || has_windows_root || relative.trim().is_empty() {
            return Err(SelfDevelopmentError::PathEscapesWorkspace(
                relative.to_string(),
            ));
        }
        if relative.split(['/', '\\']).any(|part| part == "..") {
            return Err(SelfDevelopmentError::PathEscapesWorkspace(
                relative.to_string(),
            ));
        }

        let mut resolved = self.root.clone();
        for component in candidate.components() {
            match component {
                Component::Normal(segment) => resolved.push(segment),
                Component::CurDir => {}
                Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                    return Err(SelfDevelopmentError::PathEscapesWorkspace(
                        relative.to_string(),
                    ));
                }
            }
        }

        let mut existing = resolved.as_path();
        while !existing.exists() {
            existing = existing
                .parent()
                .ok_or_else(|| SelfDevelopmentError::PathEscapesWorkspace(relative.to_string()))?;
        }
        let canonical_existing = existing
            .canonicalize()
            .map_err(|_| SelfDevelopmentError::PathEscapesWorkspace(relative.to_string()))?;
        if !canonical_existing.starts_with(&self.root) {
            return Err(SelfDevelopmentError::PathEscapesWorkspace(
                relative.to_string(),
            ));
        }

        let canonical = if resolved.exists() {
            resolved
                .canonicalize()
                .map_err(|_| SelfDevelopmentError::PathEscapesWorkspace(relative.to_string()))?
        } else {
            let suffix = resolved
                .strip_prefix(existing)
                .map_err(|_| SelfDevelopmentError::PathEscapesWorkspace(relative.to_string()))?;
            canonical_existing.join(suffix)
        };
        if !canonical.starts_with(&self.root) {
            return Err(SelfDevelopmentError::PathEscapesWorkspace(
                relative.to_string(),
            ));
        }

        Ok(canonical)
    }
```

Campaign allow-list команд целиком — `validate_command`, строки 380–554:

```rust
/// Validate a command against the workspace allow-list.
pub fn validate_command(command: &str) -> Result<(), SelfDevelopmentError> {
    let trimmed = command.trim();
    if trimmed.is_empty() {
        return Err(SelfDevelopmentError::CommandNotAllowed(
            "empty command".to_string(),
        ));
    }

    for fragment in FORBIDDEN_FRAGMENTS {
        if trimmed.contains(fragment) {
            return Err(SelfDevelopmentError::CommandNotAllowed(format!(
                "shell composition is not permitted: {fragment}"
            )));
        }
    }

    let words = trimmed.split_whitespace().collect::<Vec<_>>();
    let binary = words
        .first()
        .copied()
        .unwrap_or(trimmed)
        .trim_end_matches(".exe");
    if !ALLOWED_BINARIES.contains(&binary) {
        return Err(SelfDevelopmentError::CommandNotAllowed(trimmed.to_string()));
    }

    let first_subcommand = words.get(1).copied();
    let allowed_subcommand = match binary {
        "cargo" => matches!(first_subcommand, Some("check" | "test" | "fmt" | "clippy")),
        "npm" => matches!(first_subcommand, Some("run" | "test")),
        "npx" => matches!(first_subcommand, Some("prettier")),
        "git" => matches!(first_subcommand, Some("log")),
        _ => false,
    };
    if !allowed_subcommand {
        return Err(SelfDevelopmentError::CommandNotAllowed(trimmed.to_string()));
    }

    if binary == "git" {
        return validate_git_log_command(&words, trimmed);
    }

    if binary == "npx" {
        return validate_npx_prettier_command(&words, trimmed);
    }

    if binary == "npm" {
        let script = if first_subcommand == Some("run") {
            words.get(2).copied()
        } else {
            first_subcommand
        };
        if !matches!(
            script,
            Some("typecheck" | "check:protocol" | "test" | "test:unit" | "lint")
        ) || words
            .iter()
            .skip(if first_subcommand == Some("run") {
                3
            } else {
                2
            })
            .any(|word| !word.starts_with('-') || !matches!(*word, "--run" | "--passWithNoTests"))
        {
            return Err(SelfDevelopmentError::CommandNotAllowed(trimmed.to_string()));
        }
    }

    if binary == "cargo" {
        let mut index = 2;
        while index < words.len() {
            match words[index] {
                "--workspace"
                | "--all"
                | "--all-targets"
                | "--all-features"
                | "--no-default-features"
                | "--locked"
                | "--frozen"
                | "--offline"
                | "--lib"
                | "--tests"
                | "--bins"
                | "--examples"
                | "--benches"
                | "--release"
                | "--quiet"
                | "-q"
                | "--no-run"
                | "--doc" => index += 1,
                "--check" if first_subcommand == Some("fmt") => index += 1,
                "-p" | "--package" => {
                    let package = words.get(index + 1).copied().unwrap_or_default();
                    if package.is_empty()
                        || package.starts_with('-')
                        || !package.bytes().all(|byte| {
                            byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.')
                        })
                    {
                        return Err(SelfDevelopmentError::CommandNotAllowed(trimmed.to_string()));
                    }
                    index += 2;
                }
                "-j" | "--jobs" => {
                    let jobs = words.get(index + 1).copied().unwrap_or_default();
                    if jobs
                        .parse::<u8>()
                        .ok()
                        .filter(|jobs| (1..=32).contains(jobs))
                        .is_none()
                    {
                        return Err(SelfDevelopmentError::CommandNotAllowed(trimmed.to_string()));
                    }
                    index += 2;
                }
                "--" if first_subcommand == Some("fmt")
                    && words.get(index + 1).copied() == Some("--check") =>
                {
                    index += 2;
                }
                "--" if first_subcommand == Some("clippy") => {
                    index += 1;
                    while index < words.len() {
                        let flag = words[index];
                        let lint = words.get(index + 1).copied().unwrap_or_default();
                        if !matches!(flag, "-D" | "-W" | "-A")
                            || !(lint == "warnings" || lint.starts_with("clippy::"))
                        {
                            return Err(SelfDevelopmentError::CommandNotAllowed(
                                trimmed.to_string(),
                            ));
                        }
                        index += 2;
                    }
                }
                value
                    if first_subcommand == Some("test")
                        && !value.starts_with('-')
                        && value.bytes().all(|byte| {
                            byte.is_ascii_alphanumeric()
                                || matches!(byte, b'_' | b'-' | b':' | b'.')
                        }) =>
                {
                    index += 1;
                }
                _ if matches!(words[index], "--edition" | "--config" | "--style-edition")
                    && matches!(first_subcommand, Some("fmt" | "clippy")) =>
                {
                    let value = words.get(index + 1).copied().unwrap_or_default();
                    if value.is_empty() || value.starts_with('-') {
                        return Err(SelfDevelopmentError::CommandNotAllowed(trimmed.to_string()));
                    }
                    index += 2;
                }
                _ if matches!(words[index], "--tests" | "--benches" | "--examples")
                    && matches!(first_subcommand, Some("clippy" | "check")) =>
                {
                    index += 1;
                }
                _ if first_subcommand == Some("clippy")
                    && !words[index].starts_with('-')
                    && words[index].bytes().all(|byte| {
                        byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-' | b'.')
                    }) =>
                {
                    index += 1;
                }
                _ => return Err(SelfDevelopmentError::CommandNotAllowed(trimmed.to_string())),
            }
        }
    }

    Ok(())
}
```

Регистрация всех семи id — `crates/tool-runtime/src/registry.rs`, строки 940–995:

```rust
        for (name, description, permissions, timeout) in [
            (
                tools::self_development::TOOL_READ_FILE,
                "Read a file from the project self-development workspace",
                tools::self_development::READ_PERMISSIONS,
                tools::self_development::READ_TIMEOUT,
            ),
            (
                tools::self_development::TOOL_WRITE_FILE,
                "Write a file in the project self-development workspace",
                tools::self_development::WRITE_PERMISSIONS,
                tools::self_development::WRITE_TIMEOUT,
            ),
            (
                tools::self_development::TOOL_RUN_COMMAND,
                "Run an allow-listed command in the project self-development workspace",
                tools::self_development::COMMAND_PERMISSIONS,
                tools::self_development::COMMAND_TIMEOUT,
            ),
            (
                tools::self_development::TOOL_GIT_STATUS,
                "Show the status of the project self-development workspace",
                tools::self_development::GIT_READ_PERMISSIONS,
                tools::self_development::GIT_TIMEOUT,
            ),
            (
                tools::self_development::TOOL_GIT_DIFF,
                "Show the current diff of the project self-development workspace",
                tools::self_development::GIT_READ_PERMISSIONS,
                tools::self_development::GIT_TIMEOUT,
            ),
            (
                tools::self_development::TOOL_GIT_COMMIT,
                "Commit verified self-development changes in the project self-development workspace",
                tools::self_development::GIT_PERMISSIONS,
                tools::self_development::GIT_TIMEOUT,
            ),
            (
                tools::self_development::TOOL_GIT_PUSH,
                "Push the project self-development workspace after a passing test run",
                tools::self_development::GIT_PERMISSIONS,
                tools::self_development::GIT_TIMEOUT,
            ),
        ] {
            let timeout = if name == tools::self_development::TOOL_RUN_COMMAND {
                tools::self_development::COMMAND_TIMEOUT
            } else {
                timeout
            };
            registry.register(ToolDefinition {
                name,
                description,
                permissions,
                timeout,
            });
        }
```

Структуры аргументов (serde, `deny_unknown_fields`) — `crates/tool-runtime/src/tools/self_development.rs`, строки 679–723:

```rust
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct ReadFileInput {
    path: String,
}
```

```rust
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct WriteFileInput {
    path: String,
    content: String,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RunCommandInput {
    command: String,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct EmptyInput {}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct CommitInput {
    message: String,
}
```

Схемы в манифесте — `crates/tool-runtime/src/manifest.rs`, строки 88–106:

```rust
        "eva_workspace_read_file" => object(
            serde_json::json!({"path":string("Path relative to the project self-development workspace")}),
            &["path"],
        ),
        "eva_workspace_write_file" => object(
            serde_json::json!({"path":string("Path relative to the project self-development workspace"),"content":string("Complete UTF-8 file contents")}),
            &["path", "content"],
        ),
        "eva_workspace_run_command" => object(
            serde_json::json!({"command":string("Single allow-listed command; shell composition is forbidden")}),
            &["command"],
        ),
        "eva_workspace_git_status" | "eva_workspace_git_diff" | "eva_workspace_git_push" => {
            object(serde_json::json!({}), &[])
        }
        "eva_workspace_git_commit" => object(
            serde_json::json!({"message":string("Commit message of 1..256 bytes")}),
            &["message"],
        ),
```

Разбор аргументов и общий исполняющий процесс (таймаут, guard, ограниченный вывод) — строки 1328–1341 и 903–954:

```rust
fn parse_input<T: for<'de> Deserialize<'de>>(name: &str, value: Value) -> Result<T, ToolError> {
    serde_json::from_value(value).map_err(|error| ToolError::InvalidInput {
        tool: name.into(),
        message: error.to_string(),
    })
}

fn exec_error(error: SelfDevelopmentError) -> ToolError {
    ToolError::Execution(error.to_string())
}

fn io_error(error: impl std::fmt::Display) -> ToolError {
    ToolError::Execution(error.to_string())
}
```

```rust
async fn run_command_process(
    program: &str,
    args: &[String],
    cwd: &Path,
) -> Result<ProcessOutput, ToolError> {
    if program != "npm" {
        validate_process_egress(program, args).map_err(|error| {
            ToolError::Execution(format!("process policy denied command: {error}"))
        })?;
    }
    let mut child = Command::new(program);
    crate::execution_policy_profiles::apply_environment(&mut child);
    child
        .args(args)
        .current_dir(cwd)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .env("GIT_TERMINAL_PROMPT", "0");
    let mut child = child.spawn().map_err(io_error)?;
    let profile = ExecutionPolicyProfile::resolve("bash")
        .map_err(|error| ToolError::Execution(error.to_string()))?;
    let _guard = ProcessGuard::attach(&child, &profile)
        .map_err(|error| ToolError::Execution(format!("process guard unavailable: {error}")))?;
    let mut stdout = child
        .stdout
        .take()
        .ok_or_else(|| ToolError::Execution("stdout unavailable".into()))?;
    let mut stderr = child
        .stderr
        .take()
        .ok_or_else(|| ToolError::Execution("stderr unavailable".into()))?;
    let stdout_task = tokio::spawn(async move { read_bounded(&mut stdout).await });
    let stderr_task = tokio::spawn(async move { read_bounded(&mut stderr).await });
    let status = tokio::time::timeout(COMMAND_TIMEOUT, child.wait()).await;
    let status = match status {
        Ok(status) => status.map_err(io_error)?,
        Err(_) => {
            child.start_kill().map_err(io_error)?;
            let _ = child.wait().await;
            return Err(ToolError::TimedOut(COMMAND_TIMEOUT));
        }
    };
    let stdout = stdout_task.await.map_err(io_error)?.map_err(io_error)?;
    let stderr = stderr_task.await.map_err(io_error)?.map_err(io_error)?;
    Ok(ProcessOutput {
        status,
        stdout,
        stderr,
    })
}
```

#### `eva_workspace_read_file`

**Файл:** `crates/tool-runtime/src/tools/self_development.rs` (регистрация — `crates/tool-runtime/src/registry.rs`, схема — `crates/tool-runtime/src/manifest.rs`).

**Что делает:** читает текстовый файл из изолированного self-development чекаута. Только регулярный файл до 512 КиБ, только UTF-8. Активный workspace и каталог с запущенным `EvoHime.exe` запрещены на уровне `EvaWorkspace::open`.

**Регистрация (константы и запись в registry):**
```rust
        tools::self_development::TOOL_READ_FILE,
        "Read a file from the project self-development workspace",
        tools::self_development::READ_PERMISSIONS,
        tools::self_development::READ_TIMEOUT,
```

**Схема аргументов:**
```rust
        "eva_workspace_read_file" => object(
            serde_json::json!({"path":string("Path relative to the project self-development workspace")}),
            &["path"],
        ),
```

**Валидация аргументов:**
```rust
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct ReadFileInput {
    path: String,
}
```

**Исполнение:**
```rust
async fn read_file(workspace: &EvaWorkspace, value: Value) -> Result<ToolResult, ToolError> {
    let input: ReadFileInput = parse_input(TOOL_READ_FILE, value)?;
    let path = workspace.resolve(&input.path).map_err(exec_error)?;
    let metadata = tokio::fs::metadata(&path).await.map_err(io_error)?;
    if !metadata.is_file() || metadata.len() > MAX_READ_BYTES as u64 {
        return Err(ToolError::Execution(format!(
            "file must be regular and no larger than {MAX_READ_BYTES} bytes"
        )));
    }
    let content = tokio::fs::read_to_string(path).await.map_err(io_error)?;
    Ok(ToolResult {
        output: content.clone(),
        structured: json!({"path": input.path, "content": content}),
    })
}
```

**Ошибки и таймауты:** `InvalidInput` при отсутствии `path` или лишних полях; `Execution` при выходе за workspace, не-файле, превышении 512 КиБ и ошибках I/O; registry режет по `READ_TIMEOUT` = 10 с.

**Sandbox / ограничения путей / whitelist:** `profile_permitted(profile, depth)==true` только для `queen`/`coordinator` при `depth == 0`; обязателен отдельный `ctx.eva_workspace_root`, канонически не пересекающийся с `ctx.workspace_root`; `resolve` отклоняет абсолютные пути, Windows-корни (`\\`, `//`, `X:`), `..` и симлинк-выходы; permission — `FilesystemRead`.

**ОС:** Windows (продукт), проверки путей содержат Windows-специфику; git-проверка идёт через `git.exe` из PATH.

#### `eva_workspace_write_file`

**Файл:** `crates/tool-runtime/src/tools/self_development.rs` (регистрация — `registry.rs`, схема — `manifest.rs`).

**Что делает:** создаёт/перезаписывает файл в изолированном чекауте, требует чистый чекаут на старте сессии, запоминает SHA-256 содержимого и путь, чтобы commit стагировал только свои правки.

**Регистрация (константы и запись в registry):**
```rust
        tools::self_development::TOOL_WRITE_FILE,
        "Write a file in the project self-development workspace",
        tools::self_development::WRITE_PERMISSIONS,
        tools::self_development::WRITE_TIMEOUT,
```

**Схема аргументов:**
```rust
        "eva_workspace_write_file" => object(
            serde_json::json!({"path":string("Path relative to the project self-development workspace"),"content":string("Complete UTF-8 file contents")}),
            &["path", "content"],
        ),
```

**Валидация аргументов:**
```rust
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct WriteFileInput {
    path: String,
    content: String,
}
```

**Исполнение:**
```rust
async fn write_file(
    workspace: &EvaWorkspace,
    value: Value,
    gate: &mut TestGate,
) -> Result<ToolResult, ToolError> {
    let input: WriteFileInput = parse_input(TOOL_WRITE_FILE, value)?;
    if input.content.len() > MAX_WRITE_BYTES {
        return Err(exec_error(SelfDevelopmentError::PayloadTooLarge(
            MAX_WRITE_BYTES,
        )));
    }
    let path = workspace.resolve(&input.path).map_err(exec_error)?;
    let relative_path = path.strip_prefix(workspace.root()).map_err(io_error)?;
    if is_protected_product_path(relative_path)
        || path
            .strip_prefix(workspace.root())
            .ok()
            .and_then(|path| path.components().next())
            .is_some_and(|component| {
                component
                    .as_os_str()
                    .to_string_lossy()
                    .eq_ignore_ascii_case(".git")
            })
    {
        return Err(ToolError::Execution(
            "writes to product executables and build-output directories are forbidden".into(),
        ));
    }
    if gate.workspace_was_clean.is_none() {
        let status = git_status(workspace).await?;
        gate.set_workspace_clean(status.trim().is_empty());
        if gate.workspace_was_clean() {
            gate.baseline_head = Some(git_head(workspace).await?);
        }
    }
    if !gate.workspace_was_clean() {
        return Err(ToolError::Execution(
            "self-development requires a clean isolated checkout before editing".into(),
        ));
    }
    if let Some(parent) = path.parent() {
        tokio::fs::create_dir_all(parent).await.map_err(io_error)?;
    }
    tokio::fs::write(&path, input.content.as_bytes())
        .await
        .map_err(io_error)?;
    let relative_path = relative_path.to_string_lossy().replace('\\', "/");
    gate.record_modified_hash(&relative_path, input.content.as_bytes());
    Ok(ToolResult {
        output: format!("updated {}", input.path),
        structured: json!({"path": input.path, "bytes": input.content.len()}),
    })
}
```

**Ошибки и таймауты:** `InvalidInput` при отсутствии полей; `Execution` при `> 512 КиБ`, записи в защищённые пути, грязном чекауте и I/O-сбоях; registry режет по `WRITE_TIMEOUT` = 10 с.

**Sandbox / ограничения путей / whitelist:** те же проверки профиля/глубины/изоляции, что и у чтения; дополнительно запрещены `EvoHime.exe`, `evohime-core.exe`, `evohime-supervisor.exe` и каталоги `target`/`bin`/`obj` (строки 1222–1242), а также запись в `.git`; permission — `FilesystemWrite`; запись разрешена только при `workspace_was_clean == Some(true)`.

**ОС:** Windows (продукт); путь нормализуется в `/` перед записью в gate.

#### `eva_workspace_run_command`

**Файл:** `crates/tool-runtime/src/tools/self_development.rs` (регистрация — `registry.rs`, схема — `manifest.rs`).

**Что делает:** запускает ровно одну allow-list команду (`cargo check|test|fmt|clippy`, `npm run|test`, `npx prettier`, `git log`) с `stdin = null`, ограниченным выводом и process guard; зелёный тест при неизменном HEAD разблокирует commit/push.

**Регистрация (константы и запись в registry):**
```rust
        tools::self_development::TOOL_RUN_COMMAND,
        "Run an allow-listed command in the project self-development workspace",
        tools::self_development::COMMAND_PERMISSIONS,
        tools::self_development::COMMAND_TIMEOUT,
```

**Схема аргументов:**
```rust
        "eva_workspace_run_command" => object(
            serde_json::json!({"command":string("Single allow-listed command; shell composition is forbidden")}),
            &["command"],
        ),
```

**Валидация аргументов:**
```rust
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RunCommandInput {
    command: String,
}
```

**Исполнение:**
```rust
async fn run_command(
    workspace: &EvaWorkspace,
    value: Value,
    gate: &mut TestGate,
) -> Result<ToolResult, ToolError> {
    let input: RunCommandInput = parse_input(TOOL_RUN_COMMAND, value)?;
    validate_command(&input.command).map_err(exec_error)?;
    if !gate.workspace_was_clean() {
        return Err(ToolError::Execution(
            "self-development commands require a clean isolated checkout at session start".into(),
        ));
    }
    gate.reset();
    let mut words = input.command.split_whitespace();
    let program = words.next().ok_or_else(|| {
        exec_error(SelfDevelopmentError::CommandNotAllowed(
            "empty command".into(),
        ))
    })?;
    let args = words.map(ToOwned::to_owned).collect::<Vec<_>>();
    let command_cwd = if program == "npm" {
        let electron = workspace.root().join("desktop/evohime-electron");
        if electron.join("package.json").is_file() {
            electron
        } else {
            workspace.root().to_path_buf()
        }
    } else {
        workspace.root().to_path_buf()
    };
    let output = run_command_process(program, &args, &command_cwd).await?;
    let code = output.status.code().unwrap_or(-1);
    if is_test_command(&input.command) && code == 0 && gate.workspace_was_clean() {
        let status = git_status(workspace).await?;
        if only_self_modified_paths(&status, gate.modified_paths()) {
            let current_head = git_head(workspace).await?;
            if gate.baseline_head.as_deref() == Some(current_head.as_str()) {
                gate.record(&input.command, code);
            } else {
                gate.reset();
            }
        }
    }
    let stdout = output.stdout;
    let stderr = output.stderr;
    Ok(ToolResult {
        output: format!("exit_code: {code}\nstdout:\n{stdout}\nstderr:\n{stderr}"),
        structured: json!({"command": input.command, "stdout": stdout, "stderr": stderr, "exit_code": code}),
    })
}
```

**Ошибки и таймауты:** `InvalidInput` при отсутствии `command`; `Execution` при команде вне allow-list, грязном чекауте на старте и сбоях spawn; `ToolError::TimedOut(COMMAND_TIMEOUT)` = 300 с при превышении; вывод обрезается до 512 КиБ на поток.

**Sandbox / ограничения путей / whitelist:** `validate_command` (см. 8.1) запрещает shell-композицию (`&&`, `||`, `;`, `|`, `>`, `<`, backtick, `$(`, `&`), ограничивает бинарники `cargo|npm|npx|git` и их подкоманды, валидирует флаги `-p/-j/--edition/--config`; `validate_process_egress` + `ProcessGuard` + `ExecutionPolicyProfile::resolve("bash")`; cwd всегда внутри чекаута; `GIT_TERMINAL_PROMPT=0`.

**ОС:** Windows — запуск через `tokio::process::Command` (на Windows без shell, разбор только по пробелам).

#### `eva_workspace_git_status`

**Файл:** `crates/tool-runtime/src/tools/self_development.rs` (регистрация — `registry.rs`, схема — `manifest.rs`).

**Что делает:** показывает короткий статус чекаута (`git status --short --branch`) и используется как источник «чисто/грязно» для гейта.

**Регистрация (константы и запись в registry):**
```rust
        tools::self_development::TOOL_GIT_STATUS,
        "Show the status of the project self-development workspace",
        tools::self_development::GIT_READ_PERMISSIONS,
        tools::self_development::GIT_TIMEOUT,
```

**Схема аргументов:**
```rust
        "eva_workspace_git_status" | "eva_workspace_git_diff" | "eva_workspace_git_push" => {
            object(serde_json::json!({}), &[])
        }
```

**Валидация аргументов:**
```rust
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct EmptyInput {}
```

**Исполнение:**
```rust
async fn git_status_tool(workspace: &EvaWorkspace, value: Value) -> Result<ToolResult, ToolError> {
    let _: EmptyInput = parse_input(TOOL_GIT_STATUS, value)?;
    let output = run_process(
        "git",
        &["-c", "core.hooksPath=", "status", "--short", "--branch"],
        workspace.root(),
        Duration::from_secs(60),
    )
    .await?;
    if !output.status.success() {
        return process_error("git status", output);
    }
    process_result("git status".into(), output)
}
```

**Ошибки и таймауты:** `Execution` при ненулевом коде `git`; внутренний таймаут процесса 60 с, registry-таймаут `GIT_TIMEOUT` = 90 с.

**Sandbox / ограничения путей / whitelist:** cwd — только канонический корень чекаута; `core.hooksPath=` отключает хуки; аргументы не приходят от модели (пустая схема); permission — `GitRead`.

**ОС:** Windows (`git.exe`), вывод в UTF-8 lossy.

#### `eva_workspace_git_diff`

**Файл:** `crates/tool-runtime/src/tools/self_development.rs` (регистрация — `registry.rs`, схема — `manifest.rs`).

**Что делает:** возвращает `git diff --` по рабочему дереву изолированного чекаута.

**Регистрация (константы и запись в registry):**
```rust
        tools::self_development::TOOL_GIT_DIFF,
        "Show the current diff of the project self-development workspace",
        tools::self_development::GIT_READ_PERMISSIONS,
        tools::self_development::GIT_TIMEOUT,
```

**Схема аргументов:**
```rust
        "eva_workspace_git_status" | "eva_workspace_git_diff" | "eva_workspace_git_push" => {
            object(serde_json::json!({}), &[])
        }
```

**Валидация аргументов:**
```rust
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct EmptyInput {}
```

**Исполнение:**
```rust
async fn git_diff_tool(workspace: &EvaWorkspace, value: Value) -> Result<ToolResult, ToolError> {
    let _: EmptyInput = parse_input(TOOL_GIT_DIFF, value)?;
    let output = run_process(
        "git",
        &["-c", "core.hooksPath=", "diff", "--"],
        workspace.root(),
        Duration::from_secs(60),
    )
    .await?;
    if !output.status.success() {
        return process_error("git diff", output);
    }
    process_result("git diff".into(), output)
}
```

**Ошибки и таймауты:** `Execution` при ошибке git; процесс 60 с, registry 90 с.

**Sandbox / ограничения путей / whitelist:** фиксированные аргументы (`diff --`), без путей от модели; хуки отключены; permission — `GitRead`.

**ОС:** Windows.

#### `eva_workspace_git_commit`

**Файл:** `crates/tool-runtime/src/tools/self_development.rs` (регистрация — `registry.rs`, схема — `manifest.rs`).

**Что делает:** коммитит только те пути, которые в этой сессии изменил `eva_workspace_write_file`, после успешного теста; перед коммитом сверяет SHA-256 файлов и HEAD, после — что содержимое в `HEAD:path` совпадает и дерево чистое.

**Регистрация (константы и запись в registry):**
```rust
        tools::self_development::TOOL_GIT_COMMIT,
        "Commit verified self-development changes in the project self-development workspace",
        tools::self_development::GIT_PERMISSIONS,
        tools::self_development::GIT_TIMEOUT,
```

**Схема аргументов:**
```rust
        "eva_workspace_git_commit" => object(
            serde_json::json!({"message":string("Commit message of 1..256 bytes")}),
            &["message"],
        ),
```

**Валидация аргументов:**
```rust
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct CommitInput {
    message: String,
}
```

**Исполнение:**
```rust
async fn git_commit_tool(
    workspace: &EvaWorkspace,
    value: Value,
    gate: &mut TestGate,
) -> Result<ToolResult, ToolError> {
    let input: CommitInput = parse_input(TOOL_GIT_COMMIT, value)?;
    if input.message.trim().is_empty() || input.message.len() > 256 {
        return Err(ToolError::InvalidInput {
            tool: TOOL_GIT_COMMIT.into(),
            message: "commit requires a message of 1..256 bytes".into(),
        });
    }
    let status = git_status(workspace).await?;
    if !gate.workspace_was_clean() || !only_self_modified_paths(&status, gate.modified_paths()) {
        return Err(exec_error(SelfDevelopmentError::PushRequiresCleanWorkspace));
    }
    git_commit(workspace, &input.message, gate).await
}
```

```rust
async fn git_commit(
    workspace: &EvaWorkspace,
    message: &str,
    gate: &mut TestGate,
) -> Result<ToolResult, ToolError> {
    if !gate.has_passing_tests() {
        return Err(exec_error(SelfDevelopmentError::PushRequiresPassingTests));
    }
    if !gate.workspace_was_clean() {
        return Err(ToolError::Execution(
            "self-development commit requires a clean workspace at session start".into(),
        ));
    }
    let status = git_status(workspace).await?;
    if !only_self_modified_paths(&status, gate.modified_paths()) {
        return Err(exec_error(SelfDevelopmentError::PushRequiresCleanWorkspace));
    }
    let current_head = git_head(workspace).await?;
    if gate.baseline_head.as_deref() != Some(current_head.as_str())
        || gate.tested_head.as_deref() != Some(current_head.as_str())
    {
        return Err(ToolError::Execution(
            "workspace HEAD changed outside the self-development session".into(),
        ));
    }
    for (relative, expected_hash) in &gate.modified_hashes {
        let path = workspace.resolve(relative).map_err(exec_error)?;
        let bytes = tokio::fs::read(path).await.map_err(io_error)?;
        let actual_hash = hex::encode(sha2::Sha256::digest(bytes));
        if &actual_hash != expected_hash {
            return Err(ToolError::Execution(format!(
                "workspace file changed outside eva_workspace_write_file: {relative}"
            )));
        }
    }
    if gate.modified_paths().is_empty() {
        return Err(ToolError::Execution(
            "no files changed through eva_workspace_write_file in this session".into(),
        ));
    }
    let mut add_args = vec!["add", "--"];
    add_args.extend(gate.modified_paths().iter().map(String::as_str));
    let staged = run_process("git", &add_args, workspace.root(), Duration::from_secs(30)).await?;
    if !staged.status.success() {
        return process_error("git add self-development paths", staged);
    }
    let index = run_process(
        "git",
        &["diff", "--cached", "--name-only", "--"],
        workspace.root(),
        Duration::from_secs(20),
    )
    .await?;
    if !index.status.success()
        || index
            .stdout
            .lines()
            .any(|path| !gate.modified_paths().iter().any(|known| known == path))
    {
        return Err(ToolError::Execution(
            "Git index contains paths outside this self-development session".into(),
        ));
    }
    let commit_message = crate::tools::git::with_evohime_co_author(message);
    let mut commit_args = vec!["commit", "--only", "-m", commit_message.as_str(), "--"];
    commit_args.extend(gate.modified_paths().iter().map(String::as_str));
    let output = run_process(
        "git",
        &commit_args,
        workspace.root(),
        Duration::from_secs(60),
    )
    .await?;
    let result = process_result("git commit".into(), output)?;
    if result.structured["exit_code"] != 0 {
        return Err(ToolError::Execution(format!(
            "git commit failed: {}",
            result.output
        )));
    }
    if result.structured["exit_code"] == 0 {
        let committed_head = git_head(workspace).await?;
        for (relative, expected_hash) in &gate.modified_hashes {
            let path = workspace.resolve(relative).map_err(exec_error)?;
            let git_path = path
                .strip_prefix(workspace.root())
                .map_err(io_error)?
                .to_string_lossy()
                .replace('\\', "/");
            let spec = format!("HEAD:{git_path}");
            let output = run_process(
                "git",
                &["show", spec.as_str()],
                workspace.root(),
                Duration::from_secs(20),
            )
            .await?;
            if !output.status.success()
                || hex::encode(sha2::Sha256::digest(output.stdout.as_bytes())) != *expected_hash
            {
                return Err(ToolError::Execution(format!(
                    "committed file does not match the verified workspace content: {relative}"
                )));
            }
        }
        gate.committed_head = Some(committed_head.clone());
        gate.baseline_head = Some(committed_head.clone());
        gate.tested_head = Some(committed_head);
        let status = git_status(workspace).await?;
        if !status.trim().is_empty() {
            return Err(exec_error(SelfDevelopmentError::PushRequiresCleanWorkspace));
        }
    }
    Ok(result)
}
```

**Ошибки и таймауты:** `InvalidInput` при пустом или > 256 байт сообщении; `Execution` без зелёного теста (`PushRequiresPassingTests`), при чужих изменениях в рабочем дереве или индексе, при смене HEAD вне сессии, при расхождении хэшей; таймауты git-процессов 30/20/60/20 с, registry 90 с.

**Sandbox / ограничения путей / whitelist:** стагирование и коммит только `gate.modified_paths()`, `git commit --only`, `core.hooksPath=` не подставляется в commit, но add/commit идут по явным путям; сообщение дополняется `with_evohime_co_author`; permission — `GitWrite`.

**ОС:** Windows.

#### `eva_workspace_git_push`

**Файл:** `crates/tool-runtime/src/tools/self_development.rs` (регистрация — `registry.rs`, схема — `manifest.rs`).

**Что делает:** пушит `HEAD` в `origin` только если дерево чистое, тест зелёный, а `tested_head` и `committed_head` совпадают с текущим HEAD.

**Регистрация (константы и запись в registry):**
```rust
        tools::self_development::TOOL_GIT_PUSH,
        "Push the project self-development workspace after a passing test run",
        tools::self_development::GIT_PERMISSIONS,
        tools::self_development::GIT_TIMEOUT,
```

**Схема аргументов:**
```rust
        "eva_workspace_git_status" | "eva_workspace_git_diff" | "eva_workspace_git_push" => {
            object(serde_json::json!({}), &[])
        }
```

**Валидация аргументов:**
```rust
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct EmptyInput {}
```

**Исполнение:**
```rust
async fn git_push_tool(
    workspace: &EvaWorkspace,
    value: Value,
    gate: &mut TestGate,
) -> Result<ToolResult, ToolError> {
    let _: EmptyInput = parse_input(TOOL_GIT_PUSH, value)?;
    let status = git_status(workspace).await?;
    ensure_push_allowed(gate, !status.trim().is_empty()).map_err(exec_error)?;
    let current_head = git_head(workspace).await?;
    if gate.tested_head.as_deref() != Some(current_head.as_str())
        || gate.committed_head.as_deref() != Some(current_head.as_str())
    {
        return Err(ToolError::Execution(
            "workspace HEAD changed outside the self-development commit".into(),
        ));
    }
    let output = run_process(
        "git",
        &[
            "-c",
            "core.hooksPath=",
            "-c",
            "push.followTags=false",
            "push",
            "--porcelain",
            "origin",
            "HEAD",
        ],
        workspace.root(),
        Duration::from_secs(60),
    )
    .await?;
    if !output.status.success() {
        return process_error("git push", output);
    }
    gate.reset();
    process_result("git push".into(), output)
}
```

**Ошибки и таймауты:** `Execution` с `PushRequiresCleanWorkspace`/`PushRequiresPassingTests`/`workspace HEAD changed outside...` и при ошибке git; процесс 60 с, registry 90 с; после push gate сбрасывается.

**Sandbox / ограничения путей / whitelist:** пуш только `origin HEAD`, без тегов (`push.followTags=false`), без хуков; сеть не ограничивается доменом, но доступна только из изолированного чекаута; permission — `GitWrite`.

**ОС:** Windows.

#### `run_agent`

**Файл:** `crates/tool-runtime/src/tools/agent.rs` (адаптер и контракт), исполнение — `crates/evohime-core/src/core_agent_execution.rs` (`ToolAgent::execute_agent_run`, строки 1097–1219).

**Что делает:** запускает субагента с отдельным промптом и собственным (read-only) бюджетом шагов; возвращает только финальный ответ, без служебного «шума» инструментов. Вложенность запрещена: глубина ограничена 1. `max_steps` выбирает основной агент по объёму задачи, жёсткого верхнего потолка нет; делегированный run всегда завершается на своём конечном бюджете.

**Регистрация (константы и запись в registry):**
```rust
/// Registry identifier for agent subtask delegation.
pub const NAME: &str = "run_agent";
/// Registry identifier for Hive role-based agent delegation.
pub const HIVE_DELEGATE_NAME: &str = "hive_delegate_agent";
/// Registry identifier for registering a new Hive role / sector.
pub const HIVE_REGISTER_ROLE_NAME: &str = "hive_register_role";
/// Input contract and fan-out guidance shown in tool catalogs.
pub const DESCRIPTION: &str = "Spawn a budgeted read-only subagent with its own prompt. Input: { prompt, max_steps?, timeout_ms?, model_route? }. The subagent may read files, git history and memory, but cannot edit, run commands, browse, or delegate further. Choose max_steps from the task scope: 8 for a focused lookup, 16-32 for a broad audit across several modules, and more only when the task truly needs it; there is no fixed upper cap. One step may batch several tool calls. If the answer is partial, narrow the prompt or raise the budget and retry. Fan-out by scheduling multiple run_agent steps without depends_on.";
/// Description for Hive role-based agent delegation.
pub const HIVE_DELEGATE_DESCRIPTION: &str = "Delegate a step to a specialized Hive worker role (researcher, planner, implementer, tester, reviewer, releaser, architect, or a registered custom role). Input: { role, prompt, agent_name?, department?, plan_summary?, scope?, acceptance_criteria?, max_steps?, timeout_ms?, model_route? }. Always set agent_name to a short human-readable Russian name. Follow the project's current rules and its explicit permissions configured in the Hive. When the project permits autonomous actions, do not request per-action user approval; Core still enforces each configured capability.";
/// Description for registering a new Hive agent role and sector.
pub const HIVE_REGISTER_ROLE_DESCRIPTION: &str = "Register a new specialized Hive agent role and department/sector for the city map. Input: { role, display_name, department, objective, capabilities?, strategy? }.";
/// No additional tool permission is checked by this registry adapter.
///
/// Core still enforces the subagent's read-only permission session and depth
/// limit before the nested agent loop starts.
pub const PERMISSIONS: &[Permission] = &[];
/// Maximum advertised wall-clock budget for agent delegation.
pub const TIMEOUT: Duration = Duration::from_secs(180);
```

```rust
        registry.register(ToolDefinition {
            name: tools::agent::NAME,
            description: tools::agent::DESCRIPTION,
            permissions: tools::agent::PERMISSIONS,
            timeout: tools::agent::TIMEOUT,
        });
```

**Схема аргументов:**
```rust
        "run_agent" => object(
            serde_json::json!({
                "prompt": string("Task prompt"),
                "max_steps": {
                    "type": "integer",
                    "minimum": 1,
                    "description": "Step budget chosen from the task scope (default 8); no fixed upper cap"
                },
                "timeout_ms": integer(),
                "model_route": string("Optional model route")
            }),
            &["prompt"],
        ),
```

**Валидация аргументов:**
```rust
pub fn parse_input(input: &Value) -> Result<AgentRunInput, ToolError> {
    let prompt = input
        .get("prompt")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| ToolError::InvalidInput {
            tool: NAME.to_string(),
            message: "prompt is required".into(),
        })?
        .to_string();
    let max_steps = input
        .get("max_steps")
        .and_then(Value::as_u64)
        .map(|value| usize::try_from(value.max(1)).unwrap_or(usize::MAX));
    let timeout_ms = input
        .get("timeout_ms")
        .and_then(Value::as_u64)
        .filter(|value| *value > 0);
    let model_route = input
        .get("model_route")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string);
    Ok(AgentRunInput {
        prompt,
        max_steps,
        timeout_ms,
        model_route,
    })
}
```

**Исполнение:** registry-адаптер намеренно fail-closed:
```rust
pub async fn execute(_ctx: &ToolContext, _input: Value) -> Result<ToolResult, ToolError> {
    Err(ToolError::Execution(
        "run_agent is executed by the Core agent loop".into(),
    ))
}
```

Реальное исполнение — `crates/evohime-core/src/core_agent_execution.rs`, строки 1114–1219 (фрагмент от разбора входа до возврата результата):
```rust
        let parsed = evohime_tool_runtime::agent::parse_input(&input)?;
        if context.agent_depth >= SUBAGENT_MAX_DEPTH {
            return Err(ToolError::Execution(
                "run_agent cannot start a nested subagent".into(),
            ));
        }
        let depth = context.agent_depth.saturating_add(1);
        // The parent chooses the finite budget; there is no upper clamp here.
        // A delegated run must not turn into the windowed unbounded mode of the
        // top-level chat just because the budget exceeds 32 steps.
        let max_steps = parsed.max_steps.unwrap_or(SUBAGENT_DEFAULT_STEPS).max(1);
        let (sender, mut receiver) = tokio::sync::mpsc::channel::<crate::CoreEvent>(64);
        let events = EventSink::new(sender);
        let drain = tokio::spawn(async move { while receiver.recv().await.is_some() {} });
        // Inherit the parent's provider/profile when one is pinned, but never
        // inherit its permission mode: the subagent session stays read-only.
        let session_binding = if parent_binding.is_some() || parsed.model_route.is_some() {
            let mut binding = parent_binding.cloned().unwrap_or_default();
            binding.permission_mode = None;
            if let Some(model) = parsed.model_route.as_ref() {
                binding.model = Some(model.clone());
            }
            Some(binding)
        } else {
            None
        };
```

```rust
        let execution_context = ConversationExecutionContext {
            preferred_route_hint: hive_world.then(|| "hive".to_owned()),
            hive_project_root: hive_project_root.map(std::path::Path::to_path_buf),
            hive_project_id: hive_project_id.map(str::to_owned),
            history: Vec::new(),
            continuation_attempt: None,
            defer_completion_event: true,
            conversation_id: None,
            session_binding,
            read_only_subagent: true,
            agent_depth: depth,
            ..Default::default()
        };
        let child_task_id = format!("{parent_task_id}:sub-{}", uuid::Uuid::new_v4());
        // Cancel cooperatively instead of dropping the future: the nested run
        // still has to clear its read-only permission session on the way out.
        let run_cancel = cancellation.child_token();
        // `Box::pin` breaks the async-fn type cycle:
        // run_agent -> run_once_inner -> run_agent.
        let result = Box::pin(agent.run_once_with_cancellation(
            child_task_id,
            parsed.prompt,
            context.workspace_root.clone(),
            &events,
            run_cancel,
            execution_context,
        ))
        .await;
        drain.abort();
        match result {
            Ok(summary) => {
                let had_answer = !summary.trim().is_empty();
                let bounded = bounded_tool_output(
                    if had_answer {
                        &summary
                    } else {
                        "subagent finished without a final answer"
                    },
                    SUBAGENT_OUTPUT_BYTES,
                );
                let truncated = had_answer && bounded.len() < summary.len();
                Ok(evohime_tool_runtime::ToolResult {
                    output: format!("run_agent (depth={depth}, read-only):\n{bounded}"),
                    structured: serde_json::json!({
                        "summary": bounded,
                        "depth": depth,
                        "read_only": true,
                        "step_budget": max_steps,
                        "truncated": truncated,
                    }),
                })
            }
            Err(error) => Err(match error {
                AgentRunError::Timeout(seconds) => {
                    ToolError::TimedOut(std::time::Duration::from_secs(seconds))
                }
                AgentRunError::Cancelled => ToolError::Execution("run_agent was cancelled".into()),
                other => ToolError::Execution(bounded_tool_output(
                    &format!("run_agent failed: {other}"),
                    2_048,
                )),
            }),
        }
```

**Ошибки и таймауты:** `InvalidInput` при пустом `prompt`; `Execution` при попытке вложенности (`agent_depth >= 1`), отмене и внутренней ошибке (обрезается до 2 КиБ); `TimedOut`, если дочерний run превысил таймаут; реестровый таймаут объявлен 180 с.

**Sandbox / ограничения путей / whitelist:** read-only бюджет задаётся в Core: `SUBAGENT_MAX_DEPTH = 1`, `SUBAGENT_DEFAULT_STEPS = 8`, `SUBAGENT_OUTPUT_BYTES = 32 КиБ`; `max_steps` не имеет верхнего потолка, но делегированный run всегда конечен и на исчерпании бюджета получает дополнительный tool-free шаг для итогового отчёта. Дочерний агент получает `read_only_subagent: true` и allow-list инструментов `SUBAGENT_TOOL_ALLOWLIST` (read, read_many, glob, list_dir, grep, file_stat, sqlite_inspect/schema/query, archive_list/read, git_status/diff/log/show/blame/list_changed_files/branch_list/tag_list/remote_list, memory_search) — запись, shell, браузер, workflow, делегирование и kernel недоступны; события дочернего run дренируются, чтобы не попадать в родительский диалог.

**ОС:** Windows.

#### `hive_delegate_agent`

**Файл:** `crates/tool-runtime/src/tools/agent.rs` (разбор/описание), исполнение — `crates/evohime-core/src/hive_delegation.rs` (`execute_hive_delegate_agent`, строки 505+).

**Что делает:** делегирует шаг специализированной роли Hive (builtin: researcher, planner, implementer, tester, reviewer, releaser, architect; либо зарегистрированная custom-роль). Дочерний агент получает свой task id, шаги и (для мутирующих ролей) собственную permission-сессию; в Hive-мире файловые инструменты гейтятся «проездом» агента по карте.

**Регистрация (константы и запись в registry):**
```rust
        registry.register(ToolDefinition {
            name: tools::agent::HIVE_DELEGATE_NAME,
            description: tools::agent::HIVE_DELEGATE_DESCRIPTION,
            permissions: tools::agent::PERMISSIONS,
            timeout: tools::agent::TIMEOUT,
        });
```

**Схема аргументов:**
```rust
        "hive_delegate_agent" => object(
            serde_json::json!({
                "role": string("Worker role (researcher, planner, implementer, tester, reviewer, releaser, architect, or custom role)"),
                "prompt": string("Clear task instructions for the worker"),
                "agent_name": string("Short human-readable Russian name for this agent (e.g. 'Исследователь ядра')"),
                "department": string("Optional sector/department identifier"),
                "plan_summary": string("User-facing summary of the plan required before mutating/test steps"),
                "scope": string("For implementer: exactly one workspace-relative file or existing directory, no trailing slash, glob, semicolon or list; separate assignments for independent paths. A missing path is one new file, not a directory. Correct invalid scope; never omit it to bypass rejection."),
                "acceptance_criteria": {"type": "array", "items": string("Verifiable completion criterion")},
                "max_steps": integer(),
                "timeout_ms": integer(),
                "model_route": string("Optional model route")
            }),
            &["role", "prompt"],
        ),
```

**Валидация аргументов:**
```rust
pub fn parse_hive_delegate_input(input: &Value) -> Result<HiveDelegateInput, ToolError> {
    let opt_str = |key: &str| -> Option<String> {
        input
            .get(key)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_string)
    };
    let role = opt_str("role")
        .ok_or_else(|| ToolError::InvalidInput {
            tool: HIVE_DELEGATE_NAME.to_string(),
            message: "role is required".into(),
        })?
        .to_lowercase();
    let prompt = opt_str("prompt").ok_or_else(|| ToolError::InvalidInput {
        tool: HIVE_DELEGATE_NAME.to_string(),
        message: "prompt is required".into(),
    })?;
    let acceptance_criteria = input
        .get("acceptance_criteria")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(Value::as_str)
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .take(8)
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default();
    let max_steps = input
        .get("max_steps")
        .and_then(Value::as_u64)
        .map(|value| usize::try_from(value.max(1)).unwrap_or(usize::MAX));
    let timeout_ms = input
        .get("timeout_ms")
        .and_then(Value::as_u64)
        .filter(|value| *value > 0);
    Ok(HiveDelegateInput {
        role,
        prompt,
        agent_name: opt_str("agent_name"),
        department: opt_str("department"),
        plan_summary: opt_str("plan_summary"),
        scope: opt_str("scope"),
        acceptance_criteria,
        max_steps,
        timeout_ms,
        model_route: opt_str("model_route"),
    })
}
```

**Исполнение:** registry-адаптер fail-closed (`tools::agent::execute` → `Err(ToolError::Execution("run_agent is executed by the Core agent loop"))`); реальная работа в `crates/evohime-core/src/hive_delegation.rs`, строки 520–543:
```rust
        if !hive_world || context.agent_depth != 0 {
            return Err(ToolError::Execution(
                "hive_delegate_agent is only available to the Hive Queen at depth 0".into(),
            ));
        }
        let parsed = evohime_tool_runtime::agent::parse_hive_delegate_input(&input)?;
        let role = validate_role_slug(&parsed.role)?;
        let allowed_tools = if let Some(builtin) = builtin_role_allowed_tools(&role) {
            builtin
        } else if let Some(custom) = self.resolve_custom_role_tools(&role, project_id).await {
            custom
        } else {
            return Err(ToolError::Execution(format!(
                "unknown Hive role '{role}'; use a built-in role or register it first via hive_register_role"
            )));
        };
        let read_only = !role_requires_mutation_session(&role, &allowed_tools);
        let _plan_summary = parsed.plan_summary.as_deref();

        let max_steps = effective_hive_child_max_steps(&role, parsed.max_steps);
        let child_task_id = format!("{parent_task_id}:role-{role}-{}", uuid::Uuid::new_v4());
        let display_name =
            resolve_agent_display_name(parsed.agent_name.as_deref(), &role, &child_task_id);
```

**Ошибки и таймауты:** `InvalidInput` без `role`/`prompt`; `Execution` вне Hive-мира, при `agent_depth != 0`, неизвестной роли, недопустимом slug (`2..48` символов `[a-z0-9_-]`) и внутренних сбоях дочернего run; объявленный таймаут 180 с.

**Sandbox / ограничения путей / whitelist:** только Queen на глубине 0; роль валидируется `validate_role_slug`; инструменты роли — builtin-набор или `sanitize_custom_role_tools(capabilities)` из `hive_register_role`; `read_only` вычисляется по роли; файловые операции дочернего агента в Hive-мире проходят `HIVE_FILE_GATE_TOOLS` + `HiveChildPulseGate`; бюджет шагов `HIVE_CHILD_DEFAULT_STEPS = 16`, для `architect` минимум 8, результат обрезается до `HIVE_CHILD_OUTPUT_BYTES = 24 КиБ`.

**ОС:** Windows.

#### `hive_register_role`

**Файл:** `crates/tool-runtime/src/tools/agent.rs` (разбор), исполнение — `crates/evohime-core/src/hive_delegation.rs` (`execute_hive_register_role`, строки 725+), хранение — SQLite (`evohime_local_storage::domains::agents`).

**Что делает:** регистрирует или обновляет пользовательскую роль/сектор Hive с ограниченным набором инструментов, сохраняя ревизию агента в SQLite с каноническим хэшем.

**Регистрация (константы и запись в registry):**
```rust
        registry.register(ToolDefinition {
            name: tools::agent::HIVE_REGISTER_ROLE_NAME,
            description: tools::agent::HIVE_REGISTER_ROLE_DESCRIPTION,
            permissions: tools::agent::PERMISSIONS,
            timeout: tools::agent::TIMEOUT,
        });
```

**Схема аргументов:**
```rust
        "hive_register_role" => object(
            serde_json::json!({
                "role": string("Lowercase role id [a-z0-9_-]"),
                "display_name": string("Human-readable sector/role name"),
                "department": string("Department or sector id"),
                "objective": string("Role objective"),
                "capabilities": {"type": "array", "items": string("Requested capability (workspace.read, workspace.search, workspace.write, test.execute, git_status, git_diff, git_commit)")},
                "strategy": string("Optional strategy description")
            }),
            &["role", "display_name", "department", "objective"],
        ),
```

**Валидация аргументов:**
```rust
pub fn parse_hive_register_role_input(input: &Value) -> Result<HiveRegisterRoleInput, ToolError> {
    let req_str = |key: &str| -> Result<String, ToolError> {
        input
            .get(key)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_string)
            .ok_or_else(|| ToolError::InvalidInput {
                tool: HIVE_REGISTER_ROLE_NAME.to_string(),
                message: format!("{key} is required"),
            })
    };
    let role = req_str("role")?.to_lowercase();
    if role.len() > 48
        || !role.bytes().all(|byte| {
            byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'_' || byte == b'-'
        })
    {
        return Err(ToolError::InvalidInput {
            tool: HIVE_REGISTER_ROLE_NAME.to_string(),
            message: "role must be <= 48 chars of [a-z0-9_-]".into(),
        });
    }
    let display_name = req_str("display_name")?;
    let department = req_str("department")?.to_lowercase();
    let objective = req_str("objective")?;
    let strategy = input
        .get("strategy")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .unwrap_or(
            "Выполнять профильные задачи строго в рамках выданных прав и проверять результат.",
        )
        .to_string();
    let capabilities = input
        .get("capabilities")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(Value::as_str)
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .take(12)
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_else(|| vec!["workspace.read".into(), "workspace.search".into()]);
    Ok(HiveRegisterRoleInput {
        role,
        display_name,
        department,
        objective,
        capabilities,
        strategy,
    })
}
```

**Исполнение:** строки 732–747 `hive_delegation.rs`:
```rust
        if !hive_world || context.agent_depth != 0 {
            return Err(ToolError::Execution(
                "hive_register_role is only available to the Hive Queen at depth 0".into(),
            ));
        }
        let parsed = evohime_tool_runtime::agent::parse_hive_register_role_input(&input)?;
        let role_id = validate_role_slug(&parsed.role)?;
        if builtin_role_allowed_tools(&role_id).is_some() {
            return Err(ToolError::Execution(format!(
                "role '{role_id}' is a built-in Hive role and does not need registration"
            )));
        }
        let allowed_tools = sanitize_custom_role_tools(&parsed.capabilities);
        let journal = self.journal.as_ref().ok_or_else(|| {
            ToolError::Execution("hive_register_role requires the Core journal".into())
        })?;
```

**Ошибки и таймауты:** `InvalidInput` при пустых обязательных полях и недопустимом `role`; `Execution` вне Hive-мира, при `agent_depth != 0`, попытке переопределить builtin-роль, отсутствии journal и ошибках SQLite/валидации агента; таймаут 180 с.

**Sandbox / ограничения путей / whitelist:** только Queen/depth 0; `capabilities` обрезаются до 12 и проходят `sanitize_custom_role_tools` (белый список capability), значение по умолчанию — `workspace.read`, `workspace.search`; запись идёт в SQLite через `save_agent_revision` с `content_hash`, без доступа к файлам workspace.

**ОС:** Windows.

#### `memory_search`

**Файл:** `crates/tool-runtime/src/tools/memory.rs`; исполнение — `crates/evohime-core/src/core_agent_execution.rs`, строки 4713–4752.

**Что делает:** семантико-лексический поиск по структурированной памяти проекта (facts, constraints, experience, playbooks) в области текущего workspace/Hive-проекта; возвращает scope/kind/content/score.

**Регистрация (константы и запись в registry):**
```rust
/// Registry identifier for structured memory search.
pub const NAME: &str = "memory_search";
/// Input and output summary exposed in tool catalogs.
pub const DESCRIPTION: &str =
    "Search structured agent memory (facts, constraints, experience, playbooks) by query. Input: { query, limit? }.";
/// Permission required before memory search may be requested.
pub const PERMISSIONS: &[Permission] = &[Permission::MemorySearch];
/// Maximum duration advertised to the tool registry.
pub const TIMEOUT: Duration = Duration::from_secs(30);
```

```rust
        registry.register(ToolDefinition {
            name: tools::memory::NAME,
            description: tools::memory::DESCRIPTION,
            permissions: tools::memory::PERMISSIONS,
            timeout: tools::memory::TIMEOUT,
        });
```

**Схема аргументов:**
```rust
        "memory_search" => object(
            serde_json::json!({"query":string("Search query"),"limit":integer()}),
            &["query"],
        ),
```

**Валидация аргументов:**
```rust
pub fn parse_input(input: &Value) -> Result<(String, usize), ToolError> {
    let query = input
        .get("query")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| ToolError::InvalidInput {
            tool: NAME.to_string(),
            message: "query is required".into(),
        })?;
    let limit = input
        .get("limit")
        .and_then(Value::as_u64)
        .map(|value| value.clamp(1, 50) as usize)
        .unwrap_or(10);
    Ok((query.to_string(), limit))
}
```

**Исполнение:** адаптер fail-closed, реальный поиск в Core:
```rust
pub async fn execute(_ctx: &ToolContext, _input: Value) -> Result<ToolResult, ToolError> {
    Err(ToolError::Execution(
        "memory_search is executed by the agent memory backend".into(),
    ))
}
```

```rust
                            let (query, limit) = evohime_tool_runtime::memory::parse_input(&input)?;
                            let scope_id = task_memory::task_memory_scope_id(
                                &context.workspace_root,
                                hive_world,
                            );
                            let memories = journal
                                .search_workspace_memory(
                                    &scope_id,
                                    &query,
                                    &task_memory::now_millis().to_string(),
                                    limit as u32,
                                )
                                .await
                                .map_err(evohime_tool_runtime::ToolError::Execution)?;
```

Формат ответа (`crates/tool-runtime/src/tools/memory.rs`, строки 57–96):
```rust
pub fn format_results(query: &str, entries: &[(String, String, String, f64)]) -> ToolResult {
    if entries.is_empty() {
        return ToolResult {
            output: format!("memory_search: no matches for {query:?}"),
            structured: json!({
                "query": query,
                "count": 0,
                "matches": []
            }),
        };
    }
    let mut lines = vec![format!(
        "memory_search ({query}): {} match(es)",
        entries.len()
    )];
    let matches: Vec<Value> = entries
        .iter()
        .enumerate()
        .map(|(index, (scope, kind, content, score))| {
            lines.push(format!(
                "{}. [{scope}/{kind}] score={score:.2} {content}",
                index + 1
            ));
            json!({
                "scope": scope,
                "kind": kind,
                "content": content,
                "score": score,
            })
        })
        .collect();
    ToolResult {
        output: lines.join("\n"),
        structured: json!({
            "query": query,
            "count": entries.len(),
            "matches": matches,
        }),
    }
}
```

**Ошибки и таймауты:** `InvalidInput` без `query`; `Execution` без Core journal и при сбое SQLite-поиска; отмена задачи прерывает вызов; таймаут 30 с.

**Sandbox / ограничения путей / whitelist:** область поиска вычисляется Core (`task_memory_scope_id` по workspace/Hive-проекту), модель не может задать scope; лимит результатов жёстко 1..50; permission — `MemorySearch`.

**ОС:** Windows.

#### `goal_create`

**Файл:** `crates/tool-runtime/src/tools/goal.rs`; исполнение — `crates/evohime-core/src/core_agent_execution.rs`, строки 4753–4913.

**Что делает:** создаёт Core Goal, привязанную к текущему чату, с проверяемыми критериями. Перед созданием Core отдельным ревьюером проверяет, что критерии покрывают исходный запрос пользователя.

**Регистрация (константы и запись в registry):**
```rust
/// Registry identifier for Core goal creation by the agent.
pub const CREATE_NAME: &str = "goal_create";
/// Input and output summary for `goal_create`.
pub const CREATE_DESCRIPTION: &str = "Create and pin a Core Goal for multi-step work in the current chat. The goal belongs only to that chat and is not a workspace-wide standing goal. Input: { objective, success_criteria?: string[], continuation_budget?: integer }.";
/// Permissions required before requesting goal creation (none; Core validates workspace).
pub const CREATE_PERMISSIONS: &[Permission] = &[];
/// Maximum duration advertised for `goal_create`.
pub const CREATE_TIMEOUT: Duration = Duration::from_secs(15);
/// Default criterion statement used when `goal_create` omits `success_criteria`.
pub const DEFAULT_CRITERION_STATEMENT: &str = "Цель полностью выполнена и проверена.";
```

```rust
        registry.register(ToolDefinition {
            name: tools::goal::CREATE_NAME,
            description: tools::goal::CREATE_DESCRIPTION,
            permissions: tools::goal::CREATE_PERMISSIONS,
            timeout: tools::goal::CREATE_TIMEOUT,
        });
```

**Схема аргументов:**
```rust
        "goal_create" => object(
            serde_json::json!({
                "objective": string("Clear, measurable goal objective"),
                "success_criteria": {
                    "type": "array",
                    "items": string("Concrete verifiable criterion statement")
                },
                "continuation_budget": integer()
            }),
            &["objective"],
        ),
```

**Валидация аргументов:**
```rust
pub fn parse_create_input(input: &Value) -> Result<GoalCreateInput, ToolError> {
    let objective = input
        .get("objective")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(ToOwned::to_owned)
        .ok_or_else(|| ToolError::InvalidInput {
            tool: CREATE_NAME.to_string(),
            message: "objective is required".into(),
        })?;

    let mut success_criteria = match input.get("success_criteria") {
        None | Some(Value::Null) => Vec::new(),
        Some(Value::Array(items)) => {
            if items.len() > 16 {
                return Err(ToolError::InvalidInput {
                    tool: CREATE_NAME.to_string(),
                    message: "success_criteria must contain at most 16 items".into(),
                });
            }
            let mut parsed = Vec::with_capacity(items.len());
            for item in items {
                let text = item
                    .as_str()
                    .map(str::trim)
                    .filter(|value| !value.is_empty())
                    .ok_or_else(|| ToolError::InvalidInput {
                        tool: CREATE_NAME.to_string(),
                        message: "each success_criteria entry must be a non-empty string".into(),
                    })?;
                parsed.push(text.to_owned());
            }
            parsed
        }
        Some(_) => {
            return Err(ToolError::InvalidInput {
                tool: CREATE_NAME.to_string(),
                message: "success_criteria must be an array of strings".into(),
            });
        }
    };
    if success_criteria.is_empty() {
        success_criteria.push(DEFAULT_CRITERION_STATEMENT.to_owned());
    }

    let continuation_budget = match input.get("continuation_budget") {
        None | Some(Value::Null) => None,
        Some(value) => {
            let raw = value.as_u64().ok_or_else(|| ToolError::InvalidInput {
                tool: CREATE_NAME.to_string(),
                message: "continuation_budget must be a positive integer".into(),
            })?;
            if !(1..=50).contains(&raw) {
                return Err(ToolError::InvalidInput {
                    tool: CREATE_NAME.to_string(),
                    message: "continuation_budget must be between 1 and 50".into(),
                });
            }
            Some(raw as u32)
        }
    };

    Ok(GoalCreateInput {
        objective,
        success_criteria,
        continuation_budget,
    })
}
```

**Исполнение:** адаптер fail-closed, реальная работа в Core:
```rust
pub async fn execute_create(_ctx: &ToolContext, _input: Value) -> Result<ToolResult, ToolError> {
    Err(ToolError::Execution(
        "goal_create is executed by the Core goal runtime".into(),
    ))
}
```

```rust
                            let chat_id = conversation_id
                                .as_deref()
                                .filter(|id| !id.is_empty())
                                .ok_or_else(|| {
                                    evohime_tool_runtime::ToolError::Execution(
                                        "goal_create requires an active chat".into(),
                                    )
                                })?;
                            let journal = self.journal.as_ref().ok_or_else(|| {
                                evohime_tool_runtime::ToolError::Execution(
                                    "goal_create requires the Core journal".into(),
                                )
                            })?;
                            let parsed = evohime_tool_runtime::goal::parse_create_input(&input)?;
```

Итоговый формат ответа — `format_create_result` (`crates/tool-runtime/src/tools/goal.rs`, строки 147–173):
```rust
pub fn format_create_result(
    goal_id: &str,
    objective: &str,
    goal_status: &str,
    criteria: &[(String, String)],
) -> ToolResult {
    let criteria_summary = criteria
        .iter()
        .map(|(id, statement)| format!("{id}: {statement}"))
        .collect::<Vec<_>>()
        .join("; ");
    let output = format!(
        "goal_create: created goal '{goal_id}' (status: {goal_status}) for objective '{objective}'. Criteria: {criteria_summary}. Verify each criterion with goal_verify after checking the result."
    );
    ToolResult {
        output,
        structured: json!({
            "goal_id": goal_id,
            "objective": objective,
            "goal_status": goal_status,
            "criteria": criteria.iter().map(|(id, statement)| json!({
                "id": id,
                "statement": statement,
            })).collect::<Vec<_>>(),
        }),
    }
}
```

**Ошибки и таймауты:** `InvalidInput` без `objective`, при > 16 критериях, пустой строке критерия или `continuation_budget` вне 1..50; `InvalidInput` от Core, если ревьюер нашёл непокрытые требования; `Execution` без активного чата/journal и при сбоях SQLite; таймаут 15 с (без учёта времени ревью-модели — оно внутри того же вызова).

**Sandbox / ограничения путей / whitelist:** goal всегда привязана к чату (`chat_id`), workspace id выводится из `context.workspace_root`; критерии создаются со `status = Pending` и `provenance = User`, id — `criterion-N`; `continuation_budget` по умолчанию 12; идемпотентность через `GoalCommand` с ключом `agent-create:{task_id}:{goal_id}`; permissions — пустые, владение проверяет Core.

**ОС:** Windows.

#### `goal_verify`

**Файл:** `crates/tool-runtime/src/tools/goal.rs`; исполнение — `crates/evohime-core/src/core_agent_execution.rs`, строки 4914–5020.

**Что делает:** отмечает критерий цели выполненным, но только по ссылке на реально подтверждённое Core наблюдение инструмента из текущей задачи (`evidence_ref`), иначе отказ.

**Регистрация (константы и запись в registry):**
```rust
/// Registry identifier for Core goal criterion verification.
pub const NAME: &str = "goal_verify";
/// Input and output summary exposed in tool catalogs.
pub const DESCRIPTION: &str = "Verify a criterion against a Core-confirmed tool observation from the current task. Input: { goal_id, criterion_id, evidence_ref, evidence_summary }.";
/// Permissions required before requesting goal verification (none; Core validates ownership).
pub const PERMISSIONS: &[Permission] = &[];
/// Maximum duration advertised to the tool registry.
pub const TIMEOUT: Duration = Duration::from_secs(15);
```

```rust
        registry.register(ToolDefinition {
            name: tools::goal::NAME,
            description: tools::goal::DESCRIPTION,
            permissions: tools::goal::PERMISSIONS,
            timeout: tools::goal::TIMEOUT,
        });
```

**Схема аргументов:**
```rust
        "goal_verify" => object(
            serde_json::json!({"goal_id":string("Active Core Goal ID"),"criterion_id":string("Criterion ID to mark verified"),"evidence_ref":string("ID of a Core-confirmed tool observation from this task"),"evidence_summary":string("Concise summary of how the referenced tool output proves the criterion")}),
            &[
                "goal_id",
                "criterion_id",
                "evidence_ref",
                "evidence_summary",
            ],
        ),
```

**Валидация аргументов:**
```rust
pub fn parse_input(input: &Value) -> Result<GoalVerifyInput, ToolError> {
    let required_string = |field: &str| -> Result<String, ToolError> {
        input
            .get(field)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(ToOwned::to_owned)
            .ok_or_else(|| ToolError::InvalidInput {
                tool: NAME.to_string(),
                message: format!("{field} is required"),
            })
    };

    Ok(GoalVerifyInput {
        goal_id: required_string("goal_id")?,
        criterion_id: required_string("criterion_id")?,
        evidence_ref: required_string("evidence_ref")?,
        evidence_summary: required_string("evidence_summary")?,
    })
}
```

**Исполнение:** адаптер fail-closed (`"goal_verify is executed by the Core goal runtime"`); проверка evidence и мутация цели — строки 4921–5008:
```rust
                            let parsed = evohime_tool_runtime::goal::parse_input(&input)?;
                            let runtime = crate::goal::GoalRuntime::new(journal.clone());
                            let current = runtime
                                .get(&parsed.goal_id)
                                .await
                                .map_err(|error| {
                                    evohime_tool_runtime::ToolError::Execution(error.to_string())
                                })?
                                .ok_or_else(|| {
                                    evohime_tool_runtime::ToolError::Execution(format!(
                                        "goal '{}' not found",
                                        parsed.goal_id
                                    ))
                                })?;
                            let confirmed_evidence = journal
                                .get_scratchpad_entry(&parsed.evidence_ref)
                                .await
                                .map_err(|error| {
                                    evohime_tool_runtime::ToolError::Execution(error.to_string())
                                })?
                                .is_some_and(|entry| {
                                    is_tool_evidence_reference(
                                        &entry,
                                        &task_id,
                                        &parsed.evidence_ref,
                                    )
                                });
                            if !confirmed_evidence {
                                return Err(evohime_tool_runtime::ToolError::InvalidInput {
                                    tool: "goal_verify".into(),
                                    message: "evidence_ref must identify a Core-confirmed tool result from this task".into(),
                                });
                            }
```

**Ошибки и таймауты:** `InvalidInput` при пустых полях и неподтверждённом `evidence_ref`; `Execution` при отсутствии journal, ненайденной цели и ошибках SQLite; таймаут 15 с.

**Sandbox / ограничения путей / whitelist:** evidence принимается только как запись scratchpad с проверкой `is_tool_evidence_reference(entry, task_id, ref)` — то есть результат инструмента именно этой задачи; версия цели сверяется (`current.version`), идемпотентность — `agent-verify:{task_id}:{goal}:{criterion}:{version}:{digest}`; permissions пустые.

**ОС:** Windows.

#### `run_analysis`

**Файл:** `crates/tool-runtime/src/tools/analysis.rs`; контракт хоста — `crates/tool-runtime/src/kernel_host.rs`; исполнение — Core через trait `KernelHost`.

**Что делает:** одно ограниченное вычисление в Persistent Analysis Kernel: `json_parse`, `json_select`, `csv_summary`, `object_put`. Ни файлов, ни сети, ни shell, ни секретов.

**Регистрация (константы и запись в registry):**
```rust
/// Registry identifier for the declared analysis kernel tool.
pub const NAME: &str = "run_analysis";
/// Input and output summary exposed in tool catalogs.
pub const DESCRIPTION: &str = "Run one bounded computation in the Core-owned Persistent Analysis Kernel. Input: { operation: json_parse|csv_summary|json_select|object_put, args, logical_name?, type_hint?, sensitivity? }. No filesystem, network, shell or credential access.";
/// The kernel grants no extra authority, so the tool declares no permissions.
pub const PERMISSIONS: &[Permission] = &[];
/// Maximum duration advertised to the tool registry.
pub const TIMEOUT: Duration = Duration::from_secs(60);
/// Maximum accepted canonical argument payload, matching the kernel request bound.
pub const MAX_ARGS_BYTES: usize = 16 * 1024;
/// Maximum rendered inline result size returned to the model.
pub const MAX_INLINE_RESULT_BYTES: usize = 512 * 1024;

/// Operation names accepted by the declared input schema.
pub const OPERATIONS: &[&str] = &["json_parse", "json_select", "csv_summary", "object_put"];
/// Sensitivity names accepted by the declared input schema.
pub const SENSITIVITIES: &[&str] = &["public", "internal", "sensitive"];
```

```rust
        registry.register(ToolDefinition {
            name: tools::analysis::NAME,
            description: tools::analysis::DESCRIPTION,
            permissions: tools::analysis::PERMISSIONS,
            timeout: tools::analysis::TIMEOUT,
        });
```

**Схема аргументов:**
```rust
pub fn input_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "operation": {
                "type": "string",
                "enum": OPERATIONS,
                "description": "Kernel operation to run"
            },
            "args": {
                "description": "Operation payload: bounded text for json_parse/csv_summary, or an object for json_select/object_put",
                "anyOf": [
                    {"type": "string", "maxLength": MAX_ARGS_BYTES},
                    {
                        "type": "object",
                        "properties": {
                            "value": {},
                            "path": {
                                "type": "array",
                                "items": {"type": "string"}
                            }
                        },
                        "additionalProperties": false
                    }
                ]
            },
            "logical_name": {
                "type": "string",
                "maxLength": 128,
                "description": "Optional logical name for object_put"
            },
            "type_hint": {
                "type": "string",
                "maxLength": 128,
                "description": "Optional type label for object_put"
            },
            "sensitivity": {
                "type": "string",
                "enum": SENSITIVITIES,
                "description": "Optional sensitivity for object_put; secret objects are rejected"
            }
        },
        "required": ["operation", "args"],
        "additionalProperties": false
    })
}
```

**Валидация аргументов:**
```rust
fn bounded_name(input: &Value, field: &str) -> Result<Option<String>, ToolError> {
    match input.get(field) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(value)) => {
            if value.is_empty() || value.chars().any(char::is_control) || value.len() > 128 {
                return Err(invalid(format!("{field} is invalid")));
            }
            Ok(Some(value.clone()))
        }
        Some(_) => Err(invalid(format!("{field} must be a string"))),
    }
}
```

```rust
    let args = match input.get("args") {
        Some(Value::String(text)) => {
            if !matches!(
                operation,
                AnalysisOperation::JsonParse | AnalysisOperation::CsvSummary
            ) {
                return Err(invalid("args must be an object for this operation"));
            }
            text.as_bytes().to_vec()
        }
        Some(value @ Value::Object(_)) => {
            let payload = match operation {
                AnalysisOperation::JsonSelect => value.clone(),
                AnalysisOperation::ObjectPut => json!({
                    "logical_name": logical_name.clone().unwrap_or_else(|| "object".to_string()),
                    "type_hint": type_hint.clone().unwrap_or_else(|| "json".to_string()),
                    "value": value.get("value").cloned().unwrap_or(Value::Null),
                    "sensitivity": sensitivity.map(AnalysisSensitivity::as_str).unwrap_or("internal"),
                }),
                AnalysisOperation::JsonParse | AnalysisOperation::CsvSummary => {
                    return Err(invalid("args must be a string for this operation"))
                }
            };
            serde_json::to_vec(&payload).map_err(|_| invalid("args could not be encoded"))?
        }
        // `args` is required for every operation: kernel compute has no
        // implicit default payload, and failing closed keeps semantics explicit.
        None => return Err(invalid("args is required")),
        Some(_) => return Err(invalid("args must be a string or an object")),
    };
    if args.len() > MAX_ARGS_BYTES {
        return Err(invalid("args exceeds the kernel request bound"));
    }
```

**Исполнение:**
```rust
pub async fn execute(
    ctx: &ToolContext,
    input: Value,
    host: Option<&Arc<dyn KernelHost>>,
) -> Result<ToolResult, ToolError> {
    let request = parse_input(&input)?;
    let operation = request.operation;
    let logical_name = request.logical_name.clone();
    let Some(host) = host else {
        return Err(ToolError::Execution(
            crate::kernel_host::KERNEL_UNAVAILABLE.to_string(),
        ));
    };
    let binding = crate::KernelTaskBinding {
        task_id: ctx.task_id,
        session_id: ctx.session_id,
        workspace_root: ctx.workspace_root.clone(),
    };
    let response = host
        .execute(binding, request)
        .await
        .map_err(|error| ToolError::Execution(error.to_string()))?;

    let inline_bytes = response.inline_result.as_ref().map_or(0, Vec::len);
    if inline_bytes > MAX_INLINE_RESULT_BYTES {
        return Err(ToolError::Execution(
            crate::kernel_host::KERNEL_OUTPUT_TOO_LARGE.to_string(),
        ));
    }
    let inline = response.inline_result.as_ref().map(|bytes| {
        serde_json::from_slice::<Value>(bytes)
            .unwrap_or_else(|_| Value::String(String::from_utf8_lossy(bytes).into_owned()))
    });
    let object = response.object_ref.as_ref();
    let mut structured = json!({
        "kernel_id": response.kernel_id,
        "operation": operation.as_str(),
        "sensitivity": response.sensitivity,
        "provenance": response.provenance,
    });
    if let Some(object) = object {
        structured["object"] = json!({
            "id": object.id,
            "logical_name": object.logical_name,
            "type_hint": object.type_hint,
            "size": object.size,
            "sensitivity": object.sensitivity,
            "persistence": object.persistence,
            "content_hash": object.content_hash,
        });
    }
    if let Some(inline) = inline {
        structured["result"] = inline.clone();
        let output = format!(
            "run_analysis {} on kernel {}: {}",
            operation.as_str(),
            response.kernel_id,
            inline
        );
        return Ok(ToolResult { output, structured });
    }
    let name = object
        .map(|object| object.logical_name.as_str())
        .or(logical_name.as_deref())
        .unwrap_or("object");
    Ok(ToolResult {
        output: format!(
            "run_analysis {} on kernel {}: object '{}' stored without inlining its value",
            operation.as_str(),
            response.kernel_id,
            name
        ),
        structured,
    })
}
```

Контракт хоста — `crates/tool-runtime/src/kernel_host.rs`, строки 196–208, и типизированные коды ошибок 14–29:
```rust
/// Core-owned execution boundary for declared analysis kernel calls.
///
/// Implementations must reuse the existing kernel runtime, session storage and
/// supervisor worker. They must not create a second runtime or bypass
/// `PermissionEngine`.
pub trait KernelHost: Send + Sync {
    /// Executes one bounded kernel request for the given task binding.
    fn execute<'a>(
        &'a self,
        task: KernelTaskBinding,
        request: KernelToolRequest,
    ) -> Pin<Box<dyn Future<Output = Result<KernelToolResult, KernelToolError>> + Send + 'a>>;
}
```

**Ошибки и таймауты:** `InvalidInput` при неизвестной операции, несовпадении формы `args` с операцией, кривых `logical_name`/`type_hint`/`sensitivity`, превышении 16 КиБ и невалидном JSON (внутри kernel — `analysis_kernel_invalid_input`); `Execution` с кодами `analysis_kernel_unavailable`, `analysis_kernel_limit_exceeded`, `analysis_kernel_forbidden_capability`, `analysis_kernel_crashed`, `analysis_kernel_sensitive_inline_payload`, `analysis_kernel_output_too_large`, `analysis_kernel_storage_failed`; таймаут 60 с.

**Sandbox / ограничения путей / whitelist:** хост обязателен — без него вызов падает, никакой in-process подстановки; привязка задачи (`task_id`, `session_id`, `workspace_root`) формируется Core, модель не может её переопределить; `secret` в `sensitivity` отсутствует на уровне контракта; `object_put` по умолчанию `internal`; inline-результат ограничен 512 КиБ; permissions пустые (kernel не даёт дополнительных прав), область — `task`; max output в манифесте = 512 КиБ.

**ОС:** Windows (kernel и SQLite живут в Core); сам адаптер платформенно-нейтрален.

#### `workflow_get_catalog`

**Файл:** `crates/tool-runtime/src/tools/workflow.rs` (адаптер и декларации); исполнение — `crates/evohime-core/src/core_agent_execution.rs`, `ToolAgent::execute_workflow_tool`, строки 1271–1293.

**Что делает:** отдаёт каталог фиксированных Core-шаблонов workflow (id, версия, имя, описание, входы, доступность) — единственный способ узнать, что можно запускать.

**Регистрация (константы и запись в registry):**
```rust
/// Registry identifier for reading the Core-owned workflow template catalog.
pub const CATALOG_NAME: &str = "workflow_get_catalog";
/// Registry identifier for requesting a fixed Core-owned workflow template.
pub const START_NAME: &str = "workflow_start";
/// Registry identifier for reading a workflow run in the current workspace.
pub const STATUS_NAME: &str = "workflow_get_status";
/// Registry identifier for cooperatively cancelling a run in the current workspace.
pub const CANCEL_NAME: &str = "workflow_cancel";

const PERMISSIONS: &[Permission] = &[];
const TIMEOUT: Duration = Duration::from_secs(10);
```

```rust
pub(crate) fn definition(name: &'static str) -> crate::ToolDefinition {
    crate::ToolDefinition {
        name,
        description: match name {
            CATALOG_NAME => "List fixed Core workflow templates and their runtime availability",
            START_NAME => "Request a fixed Core workflow template; Core validates and authorizes this mutating operation before execution",
            STATUS_NAME => "Read bounded status for a workflow run in the current workspace",
            _ => "Request cooperative cancellation of a workflow run; Core validates and authorizes this mutating operation before execution",
        },
        permissions: PERMISSIONS,
        timeout: TIMEOUT,
    }
}
```

```rust
        for name in [
            tools::workflow::CATALOG_NAME,
            tools::workflow::START_NAME,
            tools::workflow::STATUS_NAME,
            tools::workflow::CANCEL_NAME,
        ] {
            registry.register(tools::workflow::definition(name));
        }
```

**Схема аргументов:**
```rust
        "workflow_get_catalog" => object(serde_json::json!({}), &[]),
```

**Валидация аргументов:**
```rust
            "workflow_get_catalog" => {
                if !input.as_object().is_some_and(serde_json::Map::is_empty) {
                    return Err(failure());
                }
```

**Исполнение:** registry-адаптер fail-closed:
```rust
pub async fn execute(_ctx: &ToolContext, _input: Value) -> Result<ToolResult, ToolError> {
    Err(ToolError::Execution(
        "workflow tools require the Core agent workflow runtime".into(),
    ))
}
```

Реальный ответ собирает Core (строки 1275–1292):
```rust
                let templates = crate::workflow_templates::catalog()
                    .into_iter()
                    .map(|template| {
                        serde_json::json!({
                            "template_id": template.template_id,
                            "version": template.version,
                            "name": template.display_name,
                            "description": template.description,
                            "inputs": template.inputs,
                            "available": true,
                            "unavailable_reason": "",
                        })
                    })
                    .collect::<Vec<_>>();
                Ok(ToolResult {
                    output: serde_json::to_string(&templates).unwrap_or_default(),
                    structured: serde_json::json!({ "templates": templates }),
                })
```

**Ошибки и таймауты:** `Execution` при непустом объекте аргументов и при вызове не из Core; таймаут 10 с; недоступность шаблонов выражается полем `available`/`unavailable_reason`, а не ошибкой.

**Sandbox / ограничения путей / whitelist:** только чтение каталога, без аргументов и без доступа к workspace; область манифеста — `task`; permissions пустые.

**ОС:** Windows.

#### `workflow_start`

**Файл:** `crates/tool-runtime/src/tools/workflow.rs`; исполнение — `crates/evohime-core/src/core_agent_execution.rs`, строки 1294–1407.

**Что делает:** запускает фиксированный шаблон: проверяет существование шаблона, разворачивает подграфы, валидирует граф и привязки, вычисляет детерминированный `run_id` (идемпотентность), занимает permit и запускает фоновой driver.

**Регистрация (константы и запись в registry):** см. общий `definition()` выше; описание для этого id:
```rust
            START_NAME => "Request a fixed Core workflow template; Core validates and authorizes this mutating operation before execution",
```

**Схема аргументов:**
```rust
        "workflow_start" => object(
            serde_json::json!({
                "template_id": string("Stable ID of a fixed Core-owned workflow template"),
                "inputs": {
                    "type": "object",
                    "description": "Template-declared string inputs",
                    "additionalProperties": {"type": "string"}
                },
                "idempotency_key": string("Optional key to deduplicate this request")
            }),
            &["template_id", "inputs"],
        ),
```

**Валидация аргументов:**
```rust
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct StartInput {
            template_id: String,
            inputs: std::collections::BTreeMap<String, String>,
            #[serde(default)]
            idempotency_key: Option<String>,
        }
```

```rust
                let request: StartInput = serde_json::from_value(input).map_err(|_| failure())?;
                if request.template_id.trim().is_empty() {
                    return Err(failure());
                }
                let Some(template) = crate::workflow_templates::template(&request.template_id)
                else {
                    return Ok(rejected("unknown_template"));
                };
```

**Исполнение:** регистрация/адаптер fail-closed как у каталога; ключевая часть Core (строки 1306–1406):
```rust
                let graph = match template.instantiate(&request.inputs) {
                    Ok(graph) => graph,
                    Err(error) => return Ok(rejected(error.code())),
                };
                let graph = match self.workflow_registry.expand_subgraphs(&graph) {
                    Ok(graph) => graph,
                    Err(_) => return Ok(rejected("workflow_binding_rejected")),
                };
                if graph.validate().is_err()
                    || self
                        .workflow_registry
                        .validate_bindings(
                            &graph,
                            &crate::ipc_bridge::workflow_parent_capabilities(),
                        )
                        .is_err()
                {
                    return Ok(rejected("workflow_binding_rejected"));
                }
                let key = request
                    .idempotency_key
                    .as_deref()
                    .filter(|key| !key.trim().is_empty())
                    .unwrap_or(task_id);
                if key.len() > 256 {
                    return Err(failure());
                }
                let digest = <sha2::Sha256 as sha2::Digest>::digest(
                    format!("{}|{}|{}", task_id, template.template_id, key).as_bytes(),
                );
                let digest_text = digest[..16]
                    .iter()
                    .map(|byte| format!("{byte:02x}"))
                    .collect::<String>();
                let run_id = format!("agent-wf-{digest_text}");
```

```rust
                let Some(permit) = self.workflow_state.tasks.try_acquire() else {
                    return Ok(rejected("background_task_capacity_exhausted"));
                };
                let runtime = crate::workflow_runtime::WorkflowRuntime::new(
                    journal.clone(),
                    Arc::clone(&self.workflow_registry),
                    Arc::new(
                        crate::workflow_adapters::CoreNodeAdapter::new(
                            journal.clone(),
                            workspace_path.clone(),
                        )
                        .with_tools(Arc::clone(&self.tools))
                        .with_module_registry(self.module_registry.clone()),
                    ),
                    Arc::clone(&self.workflow_state.approvals)
                        as Arc<dyn crate::workflow_runtime::WorkflowApprovalGate>,
                    format!(
                        "agent:{}",
                        self.selected_model.get().as_deref().unwrap_or("configured")
                    ),
                );
                let start = crate::workflow_runtime::StartWorkflowRequest {
                    run_id: run_id.clone(),
                    task_id: task_id.to_owned(),
                    workspace_path,
                    template_id: template.template_id,
                    template_version: template.version,
                    inputs: request.inputs,
                    graph,
                    parent: crate::ipc_bridge::workflow_parent_capabilities(),
                };
                if let Err(error) = runtime.start(start).await {
                    return Ok(rejected(error.code()));
                }
                let driver = runtime.clone();
                let driver_run_id = run_id.clone();
                self.workflow_state
                    .tasks
                    .spawn_reserved(permit, async move {
                        let _ = driver.drive(&driver_run_id).await;
                    })
                    .await;
                Ok(ToolResult {
                    output: format!("Workflow запущен: {run_id}"),
                    structured: serde_json::json!({ "run_id": run_id, "state": "pending", "error_code": "" }),
                })
```

**Ошибки и таймауты:** `Execution` при невалидном JSON/пустом `template_id`/ключе длиннее 256 и без journal; «мягкие» отказы приходят как `rejected(code)`: `unknown_template`, `workflow_runtime_unavailable`, `workflow_binding_rejected`, `workflow_run_outside_workspace`, `idempotency_key_conflict`, `background_task_capacity_exhausted`, коды `instantiate`/`start`; таймаут самого вызова 10 с, выполнение идёт фоном.

**Sandbox / ограничения путей / whitelist:** только фиксированные шаблоны (`workflow_templates::template`), графы нельзя создавать/редактировать; граф и привязки валидируются `graph.validate()` и `validate_bindings` с `workflow_parent_capabilities()`; `run_id` детерминирован от `task_id`+шаблона+ключа и проверяется на принадлежность текущему workspace; затрагивает mutating-класс манифеста; область — `task`; permits ограничивают параллелизм фоновых задач.

**ОС:** Windows.

#### `workflow_get_status`

**Файл:** `crates/tool-runtime/src/tools/workflow.rs`; исполнение — `crates/evohime-core/src/core_agent_execution.rs`, строки 1408–1461.

**Что делает:** читает ограниченную проекцию запуска workflow (состояния узлов и прогресс) для `run_id` из текущего workspace.

**Регистрация (константы и запись в registry):** см. `definition()`; описание:
```rust
            STATUS_NAME => "Read bounded status for a workflow run in the current workspace",
```

**Схема аргументов:**
```rust
        "workflow_get_status" | "workflow_cancel" => object(
            serde_json::json!({"run_id":string("Durable workflow run ID in the current workspace")}),
            &["run_id"],
        ),
```

**Валидация аргументов:**
```rust
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct RunInput {
            run_id: String,
        }
```

```rust
                let request: RunInput = serde_json::from_value(input).map_err(|_| failure())?;
                if request.run_id.trim().is_empty() || request.run_id.len() > 128 {
                    return Err(failure());
                }
                let Some(_run) = journal
                    .workflow_run(&request.run_id)
                    .await
                    .map_err(|error| ToolError::Execution(error.to_string()))?
                else {
                    return Ok(rejected("unknown_run"));
                };
                if !same_workspace(
                    &journal.workflow_run_workspace(&request.run_id).await,
                    workspace,
                ) {
                    return Ok(rejected("workflow_run_outside_workspace"));
                }
```

**Исполнение:**
```rust
                if tool_name == "workflow_get_status" {
                    let Some(projection) = runtime
                        .projection(&request.run_id)
                        .await
                        .map_err(|error| ToolError::Execution(error.code().into()))?
                    else {
                        return Ok(rejected("unknown_run"));
                    };
                    let structured =
                        serde_json::to_value(projection).unwrap_or(serde_json::Value::Null);
                    return Ok(ToolResult {
                        output: structured.to_string(),
                        structured,
                    });
                }
```

**Ошибки и таймауты:** `Execution` при пустом `run_id`, длиннее 128, без journal и при ошибке проекции; `rejected("unknown_run")` / `rejected("workflow_run_outside_workspace")` / `workflow_runtime_unavailable`; таймаут 10 с.

**Sandbox / ограничения путей / whitelist:** run обязан принадлежать текущему workspace (`same_workspace` по каноническим путям), проекция ограничена по размеру; только чтение; область манифеста — `task`.

**ОС:** Windows.

#### `workflow_cancel`

**Файл:** `crates/tool-runtime/src/tools/workflow.rs`; исполнение — `crates/evohime-core/src/core_agent_execution.rs`, строки 1462–1487.

**Что делает:** запрашивает кооперативную отмену запуска в текущем workspace; Core помечает его в journal и, если отмена принята, перезапускает driver, чтобы тот завершил запуск в корректном состоянии.

**Регистрация (константы и запись в registry):** см. `definition()`; описание (ветка `_`):
```rust
            _ => "Request cooperative cancellation of a workflow run; Core validates and authorizes this mutating operation before execution",
```

**Схема аргументов:**
```rust
        "workflow_get_status" | "workflow_cancel" => object(
            serde_json::json!({"run_id":string("Durable workflow run ID in the current workspace")}),
            &["run_id"],
        ),
```

**Валидация аргументов:** тот же `RunInput` с `deny_unknown_fields` и проверкой `run_id` (пусто / > 128 → отказ), что и у статуса.

**Исполнение:**
```rust
                let Some(permit) = self.workflow_state.tasks.try_acquire() else {
                    return Ok(rejected("background_task_capacity_exhausted"));
                };
                let cancelled = journal
                    .request_workflow_cancel(
                        &request.run_id,
                        crate::task_memory::now_millis() as i64,
                    )
                    .await
                    .map_err(|error| ToolError::Execution(error.to_string()))?;
                if cancelled {
                    let run_id = request.run_id.clone();
                    self.workflow_state
                        .tasks
                        .spawn_reserved(permit, async move {
                            let _ = runtime.drive(&run_id).await;
                        })
                        .await;
                } else {
                    drop(permit);
                }
                Ok(ToolResult {
                    output: format!("Workflow cancellation requested: {cancelled}"),
                    structured: serde_json::json!({ "run_id": request.run_id, "cancelled": cancelled, "error_code": if cancelled { "" } else { "not_cancellable" } }),
                })
```

**Ошибки и таймауты:** `Execution` при неверном `run_id`, без journal, ошибке SQLite; `background_task_capacity_exhausted` при исчерпании permits; `cancelled=false` + `error_code=not_cancellable`, если запуск уже завершён/не отменяем; таймаут 10 с.

**Sandbox / ограничения путей / whitelist:** принадлежность run текущему workspace проверяется до отмены; отмена только кооперативная, без жёсткого kill; это mutating-инструмент манифеста (`side_effect = Mutating`), permissions в registry пустые — авторизацию выполняет Core.

**ОС:** Windows.

### 8.2. Общий dispatcher `utility_*`

`crates/tool-runtime/src/developer_utilities.rs` — один stateless dispatcher на все девять id: без workspace, процессов, сети, модели и сохранения состояния. Лимиты: вход ≤ 256 КиБ, вывод ≤ 512 КиБ.

Строки 19–64 — версия, лимиты, все id и общие метаданные:

```rust
/// Contract version attached to every developer-utility result.
pub const VERSION: &str = "1.0.0";
/// Maximum UTF-8 input size accepted by text-based utilities.
pub const MAX_INPUT_BYTES: usize = 256 * 1024;
/// Maximum rendered output size returned by a utility.
pub const MAX_OUTPUT_BYTES: usize = 512 * 1024;

/// Tool ID for standard Base64 encoding.
pub const BASE64_ENCODE: &str = "utility_base64_encode";
/// Tool ID for standard Base64 decoding to UTF-8 text.
pub const BASE64_DECODE: &str = "utility_base64_decode";
/// Tool ID for SHA-256 text hashing.
pub const HASH_SHA256: &str = "utility_hash_sha256";
/// Tool ID for SHA-512 text hashing.
pub const HASH_SHA512: &str = "utility_hash_sha512";
/// Tool ID for pretty-printing valid JSON.
pub const JSON_FORMAT: &str = "utility_json_format";
/// Tool ID for compacting valid JSON.
pub const JSON_MINIFY: &str = "utility_json_minify";
/// Tool ID for generating a random UUID v4.
pub const UUID_V4: &str = "utility_uuid_v4";
/// Tool ID for generating a cryptographically random token.
pub const TOKEN_GENERATE: &str = "utility_token_generate";
/// Tool ID for converting text between supported case styles.
pub const TEXT_CASE: &str = "utility_text_case_convert";

/// All utility tool IDs supported by [`execute`].
pub const ALL_NAMES: &[&str] = &[
    BASE64_ENCODE,
    BASE64_DECODE,
    HASH_SHA256,
    HASH_SHA512,
    JSON_FORMAT,
    JSON_MINIFY,
    UUID_V4,
    TOKEN_GENERATE,
    TEXT_CASE,
];

/// Catalog summary shared by the pure local utilities.
pub const DESCRIPTION: &str =
    "Bounded local developer utility; no shell, filesystem, network or model call";
/// Utilities require no additional capability permission.
pub const PERMISSIONS: &[evohime_permissions::Permission] = &[];
/// Maximum runtime advertised for utility execution.
pub const TIMEOUT: Duration = Duration::from_secs(2);
```

Регистрация всех девяти — `crates/tool-runtime/src/registry.rs`, строки 911–918:

```rust
        for &name in crate::developer_utilities::ALL_NAMES {
            registry.register(ToolDefinition {
                name,
                description: crate::developer_utilities::DESCRIPTION,
                permissions: crate::developer_utilities::PERMISSIONS,
                timeout: crate::developer_utilities::TIMEOUT,
            });
        }
```

Общая валидация и сборка результата — `crates/tool-runtime/src/developer_utilities.rs`, строки 66–108:

```rust
fn text_input<'a>(name: &str, input: &'a Value) -> Result<&'a str, ToolError> {
    let text =
        input
            .get("text")
            .and_then(Value::as_str)
            .ok_or_else(|| ToolError::InvalidInput {
                tool: name.into(),
                message: "text is required".into(),
            })?;
    if text.len() > MAX_INPUT_BYTES {
        return Err(ToolError::InvalidInput {
            tool: name.into(),
            message: "input_too_large".into(),
        });
    }
    Ok(text)
}

fn result(name: &str, value: Value, output: String, kind: &str) -> Result<ToolResult, ToolError> {
    if output.len() > MAX_OUTPUT_BYTES {
        return Err(ToolError::InvalidInput {
            tool: name.into(),
            message: "output_too_large".into(),
        });
    }
    let mut structured = json!({
        "utility_id": name,
        "utility_version": VERSION,
        "implementation_revision": "developer-utilities-v1",
        "execution_kind": kind,
    });
    let Some(object) = structured.as_object_mut() else {
        return Err(ToolError::Execution(
            "utility metadata is not an object".into(),
        ));
    };
    if let Value::Object(fields) = value {
        object.extend(fields);
    } else {
        object.insert("value".into(), value);
    }
    Ok(ToolResult { output, structured })
}
```

Dispatcher (`execute`), строки 120–280 — ветки по имени:

```rust
pub async fn execute(
    _ctx: &ToolContext,
    name: &str,
    input: Value,
) -> Result<ToolResult, ToolError> {
    match name {
        BASE64_ENCODE => {
            let text = text_input(name, &input)?;
            let value = STANDARD.encode(text.as_bytes());
            result(
                name,
                json!({"encoding":"base64","value":value}),
                value,
                "pure_deterministic",
            )
        }
        BASE64_DECODE => {
            let text = text_input(name, &input)?;
            let bytes = STANDARD.decode(text).map_err(|_| ToolError::InvalidInput {
                tool: name.into(),
                message: "invalid_encoding".into(),
            })?;
            let value = String::from_utf8(bytes).map_err(|_| ToolError::InvalidInput {
                tool: name.into(),
                message: "invalid_utf8".into(),
            })?;
            result(
                name,
                json!({"encoding":"utf8","value":value}),
                value,
                "pure_deterministic",
            )
        }
        HASH_SHA256 => {
            let text = text_input(name, &input)?;
            let digest = hex::encode(Sha256::digest(text.as_bytes()));
            result(
                name,
                json!({"algorithm":"sha256","digest":digest}),
                digest,
                "pure_deterministic",
            )
        }
        HASH_SHA512 => {
            let text = text_input(name, &input)?;
            let digest = hex::encode(Sha512::digest(text.as_bytes()));
            result(
                name,
                json!({"algorithm":"sha512","digest":digest}),
                digest,
                "pure_deterministic",
            )
        }
        JSON_FORMAT | JSON_MINIFY => {
            let text = text_input(name, &input)?;
            let parsed: Value =
                serde_json::from_str(text).map_err(|error| ToolError::InvalidInput {
                    tool: name.into(),
                    message: format!("parse_error:{}", error.line()),
                })?;
            let value = if name == JSON_FORMAT {
                serde_json::to_string_pretty(&parsed)
                    .map_err(|error| ToolError::Execution(error.to_string()))?
            } else {
                serde_json::to_string(&parsed)
                    .map_err(|error| ToolError::Execution(error.to_string()))?
            };
            result(
                name,
                json!({"valid":true,"value":value}),
                value,
                "pure_deterministic",
            )
        }
        UUID_V4 => {
            if !input.as_object().is_some_and(|object| object.is_empty()) {
                return Err(ToolError::InvalidInput {
                    tool: name.into(),
                    message: "no_options_allowed".into(),
                });
            }
            let value = Uuid::new_v4().to_string();
            result(
                name,
                json!({"value":value,"random":true}),
                value,
                "secure_random",
            )
        }
        TOKEN_GENERATE => {
            let length = input.get("bytes").and_then(Value::as_u64).unwrap_or(32);
            if !(1..=128).contains(&length)
                || input
                    .as_object()
                    .map(|object| object.keys().any(|key| key != "bytes"))
                    .unwrap_or(true)
            {
                return Err(ToolError::InvalidInput {
                    tool: name.into(),
                    message: "invalid_byte_length".into(),
                });
            }
            let mut bytes = vec![0; length as usize];
            SysRng.try_fill_bytes(&mut bytes).map_err(|error| {
                ToolError::Execution(format!("secure random generation failed: {error}"))
            })?;
            let value = URL_SAFE_NO_PAD.encode(bytes);
            result(
                name,
                json!({"value":value,"bytes":length,"telemetry":"redacted"}),
                value,
                "secure_random",
            )
        }
        TEXT_CASE => {
            let text = text_input(name, &input)?;
            let mode = input.get("mode").and_then(Value::as_str).unwrap_or("lower");
            let value = match mode {
                "lower" => text.to_lowercase(),
                "upper" => text.to_uppercase(),
                "snake" => text
                    .split_whitespace()
                    .map(str::to_lowercase)
                    .collect::<Vec<_>>()
                    .join("_"),
                "kebab" => text
                    .split_whitespace()
                    .map(str::to_lowercase)
                    .collect::<Vec<_>>()
                    .join("-"),
                "camel" => text
                    .split_whitespace()
                    .enumerate()
                    .map(|(index, word)| {
                        let mut chars = word.chars();
                        let first = chars.next().unwrap_or_default();
                        if index == 0 {
                            word.to_lowercase()
                        } else {
                            let first_upper: String = first.to_uppercase().collect();
                            format!("{}{}", first_upper, chars.as_str().to_lowercase())
                        }
                    })
                    .collect::<String>(),
                _ => {
                    return Err(ToolError::InvalidInput {
                        tool: name.into(),
                        message: "unsupported_mode".into(),
                    })
                }
            };
            result(
                name,
                json!({"mode":mode,"value":value}),
                value,
                "pure_deterministic",
            )
        }
        _ => Err(ToolError::UnknownTool(name.into())),
    }
}
```

Схемы — `crates/tool-runtime/src/manifest.rs`, строки 136–153:

```rust
        "utility_base64_encode"
        | "utility_base64_decode"
        | "utility_hash_sha256"
        | "utility_hash_sha512"
        | "utility_json_format"
        | "utility_json_minify" => object(
            serde_json::json!({"text":string("Bounded UTF-8 input")}),
            &["text"],
        ),
        "utility_uuid_v4" => object(serde_json::json!({}), &[]),
        "utility_token_generate" => object(
            serde_json::json!({"bytes":{"type":"integer","minimum":1,"maximum":128}}),
            &[],
        ),
        "utility_text_case_convert" => object(
            serde_json::json!({"text":string("Bounded UTF-8 input"),"mode":{"type":"string","enum":["lower","upper","snake","kebab","camel"]}}),
            &["text"],
        ),
```

#### `utility_base64_encode`

**Файл:** `crates/tool-runtime/src/developer_utilities.rs` (регистрация — `registry.rs`, схема — `manifest.rs`).

**Что делает:** кодирует переданный UTF-8 текст в стандартный Base64 (с padding).

**Регистрация (константы и запись в registry):**
```rust
/// Tool ID for standard Base64 encoding.
pub const BASE64_ENCODE: &str = "utility_base64_encode";
```
```rust
        for &name in crate::developer_utilities::ALL_NAMES {
            registry.register(ToolDefinition {
                name,
                description: crate::developer_utilities::DESCRIPTION,
                permissions: crate::developer_utilities::PERMISSIONS,
                timeout: crate::developer_utilities::TIMEOUT,
            });
        }
```

**Схема аргументов:**
```rust
        "utility_base64_encode"
        | "utility_base64_decode"
        | "utility_hash_sha256"
        | "utility_hash_sha512"
        | "utility_json_format"
        | "utility_json_minify" => object(
            serde_json::json!({"text":string("Bounded UTF-8 input")}),
            &["text"],
        ),
```

**Валидация аргументов:** `text_input` — обязательный `text`, иначе `InvalidInput("text is required")`; длина > 256 КиБ → `InvalidInput("input_too_large")`.

**Исполнение:**
```rust
        BASE64_ENCODE => {
            let text = text_input(name, &input)?;
            let value = STANDARD.encode(text.as_bytes());
            result(
                name,
                json!({"encoding":"base64","value":value}),
                value,
                "pure_deterministic",
            )
        }
```

**Ошибки и таймауты:** `InvalidInput` (нет `text`, вход или выход слишком велики), `UnknownTool`; таймаут 2 с.

**Sandbox / ограничения путей / whitelist:** чистые вычисления: нет файлов, сети, shell, модели и состояния; лимиты 256 КиБ вход / 512 КиБ выход; `execution_kind = pure_deterministic`; permissions пустые.

**ОС:** любая — чистый Rust без I/O.

#### `utility_base64_decode`

**Файл:** `crates/tool-runtime/src/developer_utilities.rs`.

**Что делает:** декодирует стандартный Base64 и проверяет, что результат — валидный UTF-8.

**Регистрация (константы и запись в registry):**
```rust
/// Tool ID for standard Base64 decoding to UTF-8 text.
pub const BASE64_DECODE: &str = "utility_base64_decode";
```
(запись в registry — общий цикл `ALL_NAMES`, см. 8.2)

**Схема аргументов:** общая группа `utility_base64_encode ... utility_json_minify` с `required: ["text"]` (см. 8.2).

**Валидация аргументов:** `text_input` (обязательный `text`, ≤ 256 КиБ); при декодировании ошибка алфавита → `invalid_encoding`, ошибка UTF-8 → `invalid_utf8`.

**Исполнение:**
```rust
        BASE64_DECODE => {
            let text = text_input(name, &input)?;
            let bytes = STANDARD.decode(text).map_err(|_| ToolError::InvalidInput {
                tool: name.into(),
                message: "invalid_encoding".into(),
            })?;
            let value = String::from_utf8(bytes).map_err(|_| ToolError::InvalidInput {
                tool: name.into(),
                message: "invalid_utf8".into(),
            })?;
            result(
                name,
                json!({"encoding":"utf8","value":value}),
                value,
                "pure_deterministic",
            )
        }
```

**Ошибки и таймауты:** `InvalidInput` с `invalid_encoding`/`invalid_utf8`/`input_too_large`/`output_too_large`; таймаут 2 с.

**Sandbox / ограничения путей / whitelist:** те же, что у остальных утилит (чистая функция, лимиты 256/512 КиБ, без I/O, permissions пустые).

**ОС:** любая.

#### `utility_hash_sha256`

**Файл:** `crates/tool-runtime/src/developer_utilities.rs`.

**Что делает:** считает SHA-256 от текста и возвращает hex-дайджест.

**Регистрация (константы и запись в registry):**
```rust
/// Tool ID for SHA-256 text hashing.
pub const HASH_SHA256: &str = "utility_hash_sha256";
```
(запись в registry — общий цикл `ALL_NAMES`)

**Схема аргументов:** общая группа с `required: ["text"]`.

**Валидация аргументов:** `text_input` (обязательный `text`, ≤ 256 КиБ).

**Исполнение:**
```rust
        HASH_SHA256 => {
            let text = text_input(name, &input)?;
            let digest = hex::encode(Sha256::digest(text.as_bytes()));
            result(
                name,
                json!({"algorithm":"sha256","digest":digest}),
                digest,
                "pure_deterministic",
            )
        }
```

**Ошибки и таймауты:** `InvalidInput` при отсутствии `text`/превышении лимитов; таймаут 2 с.

**Sandbox / ограничения путей / whitelist:** чистая детерминированная функция (одинаковый вход → одинаковый `structured`), без I/O, лимиты 256/512 КиБ, permissions пустые.

**ОС:** любая.

#### `utility_hash_sha512`

**Файл:** `crates/tool-runtime/src/developer_utilities.rs`.

**Что делает:** считает SHA-512 от текста и возвращает hex-дайджест.

**Регистрация (константы и запись в registry):**
```rust
/// Tool ID for SHA-512 text hashing.
pub const HASH_SHA512: &str = "utility_hash_sha512";
```
(запись в registry — общий цикл `ALL_NAMES`)

**Схема аргументов:** общая группа с `required: ["text"]`.

**Валидация аргументов:** `text_input` (обязательный `text`, ≤ 256 КиБ).

**Исполнение:**
```rust
        HASH_SHA512 => {
            let text = text_input(name, &input)?;
            let digest = hex::encode(Sha512::digest(text.as_bytes()));
            result(
                name,
                json!({"algorithm":"sha512","digest":digest}),
                digest,
                "pure_deterministic",
            )
        }
```

**Ошибки и таймауты:** `InvalidInput` при отсутствии `text`/превышении лимитов; таймаут 2 с.

**Sandbox / ограничения путей / whitelist:** чистая функция без I/O, лимиты 256/512 КиБ, permissions пустые.

**ОС:** любая.

#### `utility_json_format`

**Файл:** `crates/tool-runtime/src/developer_utilities.rs`.

**Что делает:** проверяет, что текст — валидный JSON, и возвращает pretty-печать с отступами.

**Регистрация (константы и запись в registry):**
```rust
/// Tool ID for pretty-printing valid JSON.
pub const JSON_FORMAT: &str = "utility_json_format";
```
(запись в registry — общий цикл `ALL_NAMES`)

**Схема аргументов:** общая группа с `required: ["text"]`.

**Валидация аргументов:** `text_input` (≤ 256 КиБ); ошибка парсинга → `InvalidInput("parse_error:<строка>")`.

**Исполнение:**
```rust
        JSON_FORMAT | JSON_MINIFY => {
            let text = text_input(name, &input)?;
            let parsed: Value =
                serde_json::from_str(text).map_err(|error| ToolError::InvalidInput {
                    tool: name.into(),
                    message: format!("parse_error:{}", error.line()),
                })?;
            let value = if name == JSON_FORMAT {
                serde_json::to_string_pretty(&parsed)
                    .map_err(|error| ToolError::Execution(error.to_string()))?
            } else {
                serde_json::to_string(&parsed)
                    .map_err(|error| ToolError::Execution(error.to_string()))?
            };
            result(
                name,
                json!({"valid":true,"value":value}),
                value,
                "pure_deterministic",
            )
        }
```

**Ошибки и таймауты:** `InvalidInput` с `parse_error:<line>`, `input_too_large`, `output_too_large`; `Execution` только при сбое сериализации; таймаут 2 с.

**Sandbox / ограничения путей / whitelist:** чистая функция, без I/O; форматирование может раздуть вывод, поэтому действует лимит 512 КиБ; permissions пустые.

**ОС:** любая.

#### `utility_json_minify`

**Файл:** `crates/tool-runtime/src/developer_utilities.rs`.

**Что делает:** проверяет валидность JSON и возвращает компактную форму без отступов.

**Регистрация (константы и запись в registry):**
```rust
/// Tool ID for compacting valid JSON.
pub const JSON_MINIFY: &str = "utility_json_minify";
```
(запись в registry — общий цикл `ALL_NAMES`)

**Схема аргументов:** общая группа с `required: ["text"]`.

**Валидация аргументов:** `text_input` (≤ 256 КиБ); ошибка парсинга → `parse_error:<line>`.

**Исполнение:** та же ветка `JSON_FORMAT | JSON_MINIFY` (для `JSON_MINIFY` выбирается `serde_json::to_string`), см. 8.2.

**Ошибки и таймауты:** те же, что у `utility_json_format`; таймаут 2 с.

**Sandbox / ограничения путей / whitelist:** чистая функция, без I/O, лимиты 256/512 КиБ, permissions пустые.

**ОС:** любая.

#### `utility_uuid_v4`

**Файл:** `crates/tool-runtime/src/developer_utilities.rs`.

**Что делает:** генерирует случайный UUID v4.

**Регистрация (константы и запись в registry):**
```rust
/// Tool ID for generating a random UUID v4.
pub const UUID_V4: &str = "utility_uuid_v4";
```
(запись в registry — общий цикл `ALL_NAMES`)

**Схема аргументов:**
```rust
        "utility_uuid_v4" => object(serde_json::json!({}), &[]),
```

**Валидация аргументов:** объект должен быть пустым, любые поля → `InvalidInput("no_options_allowed")`.

**Исполнение:**
```rust
        UUID_V4 => {
            if !input.as_object().is_some_and(|object| object.is_empty()) {
                return Err(ToolError::InvalidInput {
                    tool: name.into(),
                    message: "no_options_allowed".into(),
                });
            }
            let value = Uuid::new_v4().to_string();
            result(
                name,
                json!({"value":value,"random":true}),
                value,
                "secure_random",
            )
        }
```

**Ошибки и таймауты:** `InvalidInput("no_options_allowed")` при аргументах; таймаут 2 с.

**Sandbox / ограничения путей / whitelist:** без I/O; результат помечен `execution_kind = secure_random` и `random: true`, чтобы его нельзя было переиспользовать как детерминированный; permissions пустые.

**ОС:** любая.

#### `utility_token_generate`

**Файл:** `crates/tool-runtime/src/developer_utilities.rs`.

**Что делает:** генерирует криптостойкий токен из `SysRng` и кодирует его URL-safe Base64 без padding.

**Регистрация (константы и запись в registry):**
```rust
/// Tool ID for generating a cryptographically random token.
pub const TOKEN_GENERATE: &str = "utility_token_generate";
```
(запись в registry — общий цикл `ALL_NAMES`)

**Схема аргументов:**
```rust
        "utility_token_generate" => object(
            serde_json::json!({"bytes":{"type":"integer","minimum":1,"maximum":128}}),
            &[],
        ),
```

**Валидация аргументов:**
```rust
            let length = input.get("bytes").and_then(Value::as_u64).unwrap_or(32);
            if !(1..=128).contains(&length)
                || input
                    .as_object()
                    .map(|object| object.keys().any(|key| key != "bytes"))
                    .unwrap_or(true)
            {
                return Err(ToolError::InvalidInput {
                    tool: name.into(),
                    message: "invalid_byte_length".into(),
                });
            }
```

**Исполнение:**
```rust
            let mut bytes = vec![0; length as usize];
            SysRng.try_fill_bytes(&mut bytes).map_err(|error| {
                ToolError::Execution(format!("secure random generation failed: {error}"))
            })?;
            let value = URL_SAFE_NO_PAD.encode(bytes);
            result(
                name,
                json!({"value":value,"bytes":length,"telemetry":"redacted"}),
                value,
                "secure_random",
            )
```

**Ошибки и таймауты:** `InvalidInput("invalid_byte_length")` при `bytes` вне 1..=128 или лишних ключах; `Execution` при отказе системного RNG; таймаут 2 с.

**Sandbox / ограничения путей / whitelist:** только `SysRng`, без I/O; значение помечено `telemetry: redacted`, чтобы токен не попадал в телеметрию; `execution_kind = secure_random`; permissions пустые.

**ОС:** любая.

#### `utility_text_case_convert`

**Файл:** `crates/tool-runtime/src/developer_utilities.rs`.

**Что делает:** переводит текст в `lower`, `upper`, `snake`, `kebab` или `camel` (по умолчанию `lower`).

**Регистрация (константы и запись в registry):**
```rust
/// Tool ID for converting text between supported case styles.
pub const TEXT_CASE: &str = "utility_text_case_convert";
```
(запись в registry — общий цикл `ALL_NAMES`)

**Схема аргументов:**
```rust
        "utility_text_case_convert" => object(
            serde_json::json!({"text":string("Bounded UTF-8 input"),"mode":{"type":"string","enum":["lower","upper","snake","kebab","camel"]}}),
            &["text"],
        ),
```

**Валидация аргументов:** `text_input` (обязательный `text`, ≤ 256 КиБ); `mode` отсутствует → `"lower"`; неизвестный `mode` → `InvalidInput("unsupported_mode")`.

**Исполнение:** ветка `TEXT_CASE` из общего dispatcher (см. 8.2) — `lower`/`upper` через `to_lowercase`/`to_uppercase`, `snake`/`kebab` через `split_whitespace` + join, `camel` — первое слово в нижнем регистре, остальные с заглавной буквы.

**Ошибки и таймауты:** `InvalidInput` с `unsupported_mode`, `text is required`, `input_too_large`, `output_too_large`; таймаут 2 с.

**Sandbox / ограничения путей / whitelist:** чистая функция, без I/O, лимиты 256/512 КиБ, `execution_kind = pure_deterministic`, permissions пустые.

**ОС:** любая.


## 9. Полнота справочника

| Раздел | Инструментов | Подразделы |
|---|---:|---|
| 2. Файловая система | 9 | `read`, `read_many`, `file_delete`, `file_move`, `file_copy`, `file_stat`, `mkdir`, `write`, `edit` |
| 3. Поиск, каталог, SQLite, логи | 11 | `glob`, `list_dir`, `grep`, `tool_search`, `tool_describe`, `skill_load`, `sqlite_inspect`, `sqlite_schema`, `sqlite_query`, `logs_tail`, `logs_grep` |
| 4. Команды и скрипты | 3 | `bash`, `shell`, `run_script` |
| 5. Git: базовые операции | 9 | `git_status` … `git_list_changed_files` |
| 6. Git advanced, Cargo, приложения | 30 | 20 git-инструментов, 3 worktree, 5 cargo, 2 app |
| 7. Сеть, браузер, MCP, изображения, архивы | 16 | `web_fetch`, 2 browser, 6 retired browser_session, `image_generate`, 2 MCP, 4 archive |
| 8. Субагенты, саморазвитие, память, цели, анализ, workflow, утилиты | 27 | 7 `eva_workspace_*`, 3 agent, `memory_search`, 2 goal, `run_analysis`, 4 workflow, 9 utility |
| **Итого (историческая сверка)** | **105** | актуальное число реестра указано выше |

Как проверялось:

- прочитан исходный код `crates/tool-runtime` и связанных модулей Core; все блоки кода вставлены дословно с путями и диапазонами строк;
- для git-блока дополнительно выполнена сверка каждого Rust-блока с исходником скриптом (65 блоков);
- локальная сборка, `cargo test/check` и npm-тесты **не запускались** — по правилу 4 `AGENTS.md` их выполняет CI;
- репозиторий не изменялся, кроме добавления этого файла.

