# 214.2. Реальное закрепление модели при назначении

Blocking: [214.1](214-1-hive-role-models.md), существующие direct Hive
admission, изоляция Codex и завершение lifecycle. Optional: 193/208.

## Runtime

В `core_agent_execution.rs` на доверенном начале Queen run разрешить
и зафиксировать immutable snapshot effective role policy (revision/digest).
Переиспользовать `HiveDelivery` из `hive_delegation.rs`: общий evidence,
direct admission и child context остаются общими; snapshot не меняется
при выборе другой роли. В `execute_hive_delegate_agent_reserved` роль
уже прошла gate, затем точная пара role/model/effort выбирается из
закреплённой конфигурации. Не передавать model/effort как свободные поля
модельного tool input; не создавать отдельную очередь или новые права.
Одиночный, пакетный и внутренний survey dispatch используют один resolver,
не подменяют роль/модель при нехватке слотов.

Сохранить actual per-assignment selection в существующем
`evohime-local-storage/src/hive_codex_session_store.rs::CodexAssignment`
и связанной записи: additive typed nullable effort для legacy, policy
revision/digest и parent binding при необходимости. Проверить SQL
migration и exact immutable equality до reserve/bind. Включить закреплённый
effort/policy в проверяемый контракт назначения; не угадывать отсутствующий
effort старой записи. Не хранить system prompt или raw provider response.
При невозможности восстановить исходный pin пометить recovery_required,
не повторять оплачиваемый/model turn под новой настройкой.

`hive_codex_session.rs::create/begin` использует закреплённую пару при
каждом turn; убрать независимый незафиксированный effort параметр либо
проверять его exact against assignment. Подтверждать thread model/provider,
изоляцию, запрет fallback и включённый допуск по фактической модели,
serviceTierForTurn=default. Ошибка/depletion одной роли — явный bounded
отказ/partial, другие разрешённые назначения не получают обхода
лимита. Параллельные модели не означают независимую квоту аккаунта.
Если потребуется улучшение кеша `HiveCodexProcess::admission`, использовать
bounded model-keyed cache с тем же коротким TTL и invalidation, не создавать
бюджет на модель, не выводить свободные слоты из процентов.

API Model Gateway и generic `child_executor/lazy_delegation` не пропускают
Codex override. Для расширения API сначала подтвердить typed route+profile
pin, exact model catalogue и compatible per-model effort/limits,
провайдерские общие окна/сведения об оплате (208); учесть уже раздельную
primary/fallback config и не переводить роль на fallback/model другого
provider. Только после соответствующей реализации/приёмки UI вправе
показывать поддержку API. Обычный Chat SessionBinding не меняется.

## Recovery, rollback, verification

Сохранить текущий task ownership, permissions, project admission,
branch/worktree правила, restart/recovery, cancellation и evidence.
После подтверждённой остановки/ошибки модель не меняется автоматически.
Тесты с synthetic app-server: parent/child exact distinct model+effort,
две одновременные роли и 5 независимых детей (без роста лимитов),
role override не меняет инструменты, изменение settings во время run не
влияет на новые поручения этой Queen, запрещённая модель/effort и
quota-denial не запускают дополнительный turn, отсутствующий pin или
mismatch после рестарта запрещает replay, UI actual selection исходит
из durable record. Rollback — снять overrides для новых runs, не менять
сохранённые назначения. CI only; без локальной сборки и тестов.
