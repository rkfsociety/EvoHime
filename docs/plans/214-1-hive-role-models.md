# 214.1. Настройки и закреплённый контракт роли

Blocking: [214.0](214-0-hive-role-models.md), исправленный существующий
Codex lifecycle. Optional: 193 (общий каталог ролей).

## Контракт и хранение

В существующем `HiveSettings` — typed optional Codex role policy:
глобальный default остаётся существующими двумя полями; отдельные
наследуемые пары Queen, workers и bounded карта известных прямых roles.
Использовать общий перечень реальных built-in ролей из
`hive_delegation.rs::builtin_role_allowed_tools`, не второй независимый
словарь UI и не произвольное модельное имя роли. Custom role пока наследует
worker/default. Queen выбирается по trusted assignment, а не тексту slug
поручения; child с названием «queen» не получает её настройки.

Для каждой пары вычислять model и effort отдельно (exact role →
all-workers → global; для Queen — queen → global). Определить семантику
серии изменений: либо весь затронутый набор effective pairs валиден, либо
сохранённая политика не изменяется. Отсутствие нового поля в старом JSON
сохраняет старое поведение. Не менять текущие значения и не мигрировать
пользовательские настройки в другую пару.

Переиспользовать storage revision/CAS `EventJournal` и подход
`set_hive_project_max_parallel_subagents`/автономных настроек:
изменение только через аутентифицированную Shell. Устаревший полный
snapshot/daemon не стирает и не подменяет authoritative override.
Обновление общего backend/model/effort проверяет затронутые effective
pairs в активной Codex policy, без изменения сохранённой API-конфигурации.
Сохранение не запускает inference, проектную работу, новые дети или
платное действие.

## Проверка каталога

Реальный модельный slug и поддерживаемый effort из
`HiveCodexProcess::validate_selection` (account/read, bounded model/list),
не frontend defaults. Переиспользовать один ограниченный read-only
catalog snapshot для проверки distinct effective pairs и существующий
`probe_isolation` только для нужных distinct моделей. Проверка не
запускает turn. Timeout, закрытый отказ при неизвестном аккаунте,
удалённой/скрытой модели, недоступном backend или неподдержанном effort.
Не хранить credentials/raw account payload в policy.

## Recovery, rollback, CI

Изменение только при подтверждённом сохранении ревизии; конфликт — reload,
не повтор с устаревшими данными. Политика применяется к новым Queen runs.
Rollback — явное снятие overrides через тот же durable setter, не удаление
старых журналов. Тесты: legacy no-op; Queen Astra и workers Luna;
конкретный reviewer и отдельно inherited effort; custom-role inheritance;
несовместимые пары после смены default; unknown/скрытые модели, invalid
role/values, stale full snapshot/CAS и non-shell отказ. Документы и
контракт обновить, все проверки в CI по [AGENTS.md](../../AGENTS.md).
