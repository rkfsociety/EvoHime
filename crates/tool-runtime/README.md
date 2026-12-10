# evohime-tool-runtime

Локальный runtime инструментов для `evohime-core`.

Поддерживаемые инструменты включают `read`, `write`, `edit`, `grep`, `glob`, `list_dir`, `bash`, `shell`, `web_fetch`, `file_*`, `mkdir`, Git, MCP и дополнительные browser-адаптеры. Все вызовы проходят через workspace sandbox, permissions, cancellation, timeout и approval gate.

Runtime не является веб-сервисом и не зависит от browser UI. Desktop UI только отображает события Core; бизнес-логика инструментов остаётся в Rust.
