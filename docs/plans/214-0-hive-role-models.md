# План 214. Роли Улья: независимый выбор модели и уровня рассуждений

Статус: **план, реализация не начата**. Постановка Романа 26.12.2026:
Королева может работать, например, на Astra, а исполнители — на Luna.
Это выбор пользователя, а не указание сменить текущую модель, аккаунт,
режим исполнения или увеличить расход. Названия из примера не являются
идентификаторами модели; используются только точные записи каталога backend.

## Контракт

Одна настройка в Улье, четыре уровня выбора:
1. Существующая общая модель и reasoning остаются наследуемым default.
2. Отдельная пара для Королевы (действительный depth 0, без child role).
3. Общая пара для всех исполнителей — удобный способ задать Luna один раз.
4. Дополнительная пара для конкретной поддерживаемой роли: researcher,
   planner, architect, reviewer, implementer, tester, releaser.
   Существующие custom roles наследуют уровень исполнителей; они не получают
   настройку другой роли по похожему имени.

Модель и reasoning могут наследоваться независимо. Пустое значение означает
наследование, не неизвестную/автоматически выбранную модель. При изменении
default проверяются все затронутые эффективные пары. Несовместимая пара
отклоняется с конкретной причиной; без явного выбора не подставлять соседнее
значение reasoning. Настройки не меняют права, роль, инструменты, scope,
число агентов, бюджет, провайдера и режим.

Первые реализуемые этапы относятся **к прямому Hive Codex CLI**. Его
app-server умеет отдельные изолированные threads с точной моделью. API
Model Gateway, portable/Android и generic typed child executor сохраняют
существующий default и не обещают поддержку overrides до собственной
runtime-интеграции. Не создавать кросс-провайдерную маршрутизацию ради роли.
Настройка общая для Улья, не меняет индивидуальные лимиты проекта.

## Подтверждённое исходное состояние (2a4fa3d)

- `crates/evohime-hive-contract/src/settings.rs`: всего одна пара
  `hive_codex_model` / `hive_codex_reasoning_effort`, отдельная от API route.
- `crates/evohime-core/src/core_agent_execution.rs` выбирает
  `CodexSelection` из settings для Королевы, для дочерней задачи копирует
  `self.hive_delivery.codex`. Все роли используют один выбор.
- `hive_delegation.rs::execute_hive_delegate_agent_reserved` проверяет
  slug, registered/custom role policy и scope; создаёт child context
  с `child_role` и общим `HiveDelivery` (evidence и direct admission).
- `hive_codex_session.rs::HiveCodexSession::create/begin` закрепляет
  модель, изолированный thread, выключает provider fallback и проходит
  проверку account/model/list/effort и включённого допуска.
- `hive_codex_session_store.rs::CodexAssignment` хранит assignment id,
  role, model, scope_hash; effort и policy digest не закреплены явно.
- `hive_codex_process.rs::validate_selection/admission` проверяет
  реальный каталог и account windows; кеш допуска одного model slug не
  означает независимую квоту моделей.
- API Hive использует отдельный gateway profile/model. Обычный chat
  model pin намеренно не вливает выбранную модель в Hive. Передача
  произвольного selected_model не решает проверку маршрута, квоты и fallback.
- `lazy_delegation.rs` и `child_executor.rs` — отдельный typed workflow
  path, не тот же прямой Codex tool; их поддержка не считается реализованной.

## Зависимости и границы

Blocking: восстановленная подтверждённая работа прямой автономной
делегации и CI текущего исправления, действующий lifecycle/isolation
плана 209, его существующие security gates. Не ждать несвязанных дальних
этапов 209, но не расширять проблемный runtime до исправления регрессии.
Optional: 213 для оформления того же экрана настроек; 193 для общих
typed roles и 208 для будущей интеграции gateway quotas. Никаких новых
очередей, отдельного app-server на каждую роль или автоматического
выбора/повышения модели по тексту задачи.

Этапы: [214.1](214-1-hive-role-models.md) — контракт/settings,
[214.2](214-2-hive-role-models.md) — actual routing и recovery,
[214.3](214-3-hive-role-models.md) — IPC и интерфейс,
[214.4](214-4-hive-role-models.md) — CI, живая приёмка и закрытие.
Канонический домен после закрытия:
[architecture/hive.md](../architecture/hive.md).
