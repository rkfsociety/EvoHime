# План 208.1 — Контракт, storage и совместимость лимитов моделей

## Scope и изменяемые контракты

1. Ввести явный `TrafficScope` (`chat` / `hive`) во внутренний model request
   context и провести его от Core task/session binding до provider admission и
   dispatch journal. Hive child tasks сохраняют Hive scope.
2. Ввести режим лимитов `auto` / `manual` для профиля, модели и scope. Для
   профилей без существующих явных caps default — Auto. Старые включённые
   ненулевые caps читаются как Manual; их значения не мигрируют в auto estimate.
3. Ввести typed запись выученной оценки четырёх окон: nullable cap каждого
   окна, provider/model/profile scope, источник наблюдения, число подтверждений,
   уверенность, время последнего обновления и версия алгоритма. `Unknown` не
   кодируется нулём, потому что manual zero означает unlimited.
4. Хранить оценки и историю калибровки в SQLite, принадлежащей Core. Добавить
   миграцию и bounded store API. Использовать существующие model dispatch
   markers для оконного учёта; добавить scope только если текущего контракта
   недостаточно. Не создавать дублирующий журнал запросов.
5. Provider settings сохраняют только пользовательский режим и явные ручные
   значения. Learned caps хранятся отдельно, поэтому обучение не перезаписывает
   профиль и ручной возврат к Auto не теряет накопленную оценку.
6. Добавить Core-facing trait/событие для gateway feedback и загрузки
   сохранённых оценок. `model-gateway` не получает прямую зависимость от
   `evohime-local-storage`.

## Зависимости

### Блокирующие

- План 208.0; `model_requests` dispatch lifecycle; актуальный SQLite migration
  runner и backup contract; provider profile identity; session/task binding.

### Опциональные

- Существующие model catalog capability records: не расширять их rate-limit
  семантикой, если они не являются источником provider rate limit.

## Хранение и recovery

- Ключ оценки включает traffic scope, стабильную идентичность provider
  profile/route и точный model ID. Секреты и необратимые digest от ключей не
  входят в ключ или payload.
- Хранить только bounded число последних нормализованных сигналов на ключ;
  истёкшие request markers очищать через существующий retention owner.
- Core restart загружает learned estimates заново. Pending request и его
  sleep/retry state не сериализуются и не возобновляются.
- Миграция аддитивная. Ошибка загрузки learned state не меняет и не удаляет
  manual configuration; конфигурация остаётся валидной.

## Verification

- Storage round-trip для Auto estimate всех четырёх окон, scope, source,
  confidence и алгоритм-версии.
- Миграция со старой схемы и восстановление backup.
- Совместимость старых provider JSON: явный ручной cap остаётся Manual;
  пустая/новая запись становится Auto; неизвестные/неполные estimates не
  превращаются в нулевые caps.
- Scope-key tests доказывают, что одинаковый provider/model в Chat и Hive
  имеет раздельные данные, а чаты между собой делят одну запись.

## Rollback

- Отключить применение auto estimates и оставить прежние manual config values.
  Аддитивные learned rows можно оставить неиспользуемыми; ручной JSON и
  совместимый IPC не требуют destructive migration.

## Критерии выхода

- [ ] Core владеет durable learned state.
- [ ] `TrafficScope` подтверждён авторитетным контекстом и попадает в dispatch
      history без prompt/secret данных.
- [ ] Существующие ручные значения и старые профили сохраняют смысл.
