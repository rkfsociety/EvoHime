# План 208.0 — Автоматическая калибровка лимитов моделей

Статус: Частично: scoped evidence, durable estimates, ручные лимиты и cooldown. Проверить автоматический admission и продолжение одного запроса после rate limit без увеличения прав. Сохраняются ручной режим и существующий Core-owned model gateway.

## Исходный контекст checkout (исторический)

- `ModelRateLimitConfig` и ProviderForm уже хранят четыре числовых лимита;
  ноль в ручной конфигурации означает отсутствие локального cap.
- В Улье `HiveSettings.save_active_model_limits` уже разделяет ручные настройки
  по провайдеру и модели для основного и резервного маршрутов. При переключении
  модели в `OperationsPanel` учитывается черновик настроек. При добавлении Auto
  сохранить это поведение и проверить миграцию обоих маршрутов.
- `ModelGateway` проверяет rolling-окна перед отправкой и ждёт следующий слот.
  Существуют scoped markers и durable estimates; ожидающая отправка остаётся process-local.
- Gateway разбирает `Retry-After` и provider pacing hints, но общий retry
  ограничен числом попыток; после этого rate-limit ответ может стать ошибкой.
- Core уже журналирует model dispatch; Hive получает агрегаты dispatch-окон
  через свой контракт и запускает модельные задачи через Core.

## Цель

Без ручного заполнения значений для каждой модели автоматически подобрать и
сохранять RPM, RPH, RP4H и RPD. Локальное ограничение должно отложить отправку
до ближайшего свободного слота. Распознанный provider request-rate limit должен
поставить текущий запрос на cooldown и повторить его, пока Core работает.

## Подтверждённые продуктовые решения

- Auto включён по умолчанию для новых моделей и профилей без явного ручного
  cap. Существующие явные ручные значения сохраняются как Manual.
- Настройки и история Chat общие для всех чатов; настройки и история Hive общие
  для всех его агентов. Это два независимых traffic scope. Одинаковые модель,
  профиль и числовые настройки в обоих scope не объединяют счётчики.
- Объём функции ограничен RPM/RPH/RP4H/RPD. TPM, токеновые/денежные квоты,
  context length и concurrency сюда не входят.
- Выученные оценки переживают перезапуск Core. Ожидающая отправка и её wait
  остаются process-local; после перезапуска автоматическое продолжение не
  требуется.
- Сначала используются явные provider limit/reset hints. Если длинные окна
  неизвестны, стартовая оценка выводится из RPM: `RPH ≈ RPM × 60`,
  `RP4H ≈ RPM × 240`, `RPD ≈ RPM × 1,440`; это приблизительные значения,
  постепенно поправляемые по наблюдениям. Автоматических probe-запросов нет.
- Ручной режим имеет приоритет над Auto для выбранного профиля, модели и
  traffic scope. Ручные поля остаются доступными; их ноль сохраняет нынешний
  смысл «не ограничивать этим окном».

## Границы и инварианты

- Один Core-owned runtime limiter обслуживает Chat и Hive с явным scope в ключе
  `(scope, provider profile/route, exact model)`. Scope берётся из авторитетного
  task/session binding, не угадывается по prompt или model name.
- Локальный cap ограничивает начало каждого фактического provider attempt.
  Если заполнено несколько окон, ожидание заканчивается при первом следующем
  доступном слоте по всем четырём окнам.
- Rate-limit wait не расходует обычный retry budget или per-attempt HTTP timeout
  и не превращает достигнутый cap в terminal task failure. Пользовательская
  отмена и завершение Core продолжают прекращать process-local ожидание.
- Сохраняются только нормализованные числовые оценки и ограниченные метаданные;
  raw provider bodies, secret headers и credentials не записываются.
- Renderer показывает typed Core projection и не читает SQLite напрямую.
  Новый scheduler не создаётся.

## Зависимости

### Блокирующие

- `evohime-model-gateway` request gate, model route configuration и retry
  classification;
- Core model request context, dispatch journal и SQLite owner;
- Hive settings, Hive task/session binding и существующая read-only projection;
- authenticated desktop IPC и настройки ProviderForm/OperationsPanel.

### Опциональные

- Provider-specific rate-limit headers, если вендор документирует их семантику.
  При отсутствии headers обучение работает на наблюдаемой частоте, cooldown и
  успешных dispatch.

## Этапы

- [Этап 1 — контракт, storage и совместимость](./208-1-core-adaptive-model-request-limits.md)
- [Этап 2 — обучение, admission и ожидание](./208-2-core-adaptive-model-request-limits.md)
- [Этап 3 — IPC и настройки Auto/Manual](./208-3-core-adaptive-model-request-limits.md)
- [Этап 4 — проверка, release evidence и закрытие](./208-4-core-adaptive-model-request-limits.md)

## Критерии готовности

- [ ] Новая модель работает в Auto без ручного ввода четырёх caps.
- [ ] Chat и Hive имеют общие счётчики внутри своего scope и независимые
      счётчики между scope.
- [ ] Оценки четырёх окон сохраняются и применяются после перезапуска Core.
- [ ] Локальный cap и распознанный provider rate limit ожидают доступности
      запроса без ошибки только из-за исчерпания окна.
- [ ] Существующие ручные значения не ослабляются миграцией и могут быть
      заменены Auto явным действием пользователя.
- [ ] UI показывает источник и уверенность приблизительной оценки без доступа
      к runtime storage.

## Non-goals

Token/minute и billing quota; concurrency; context window и output token caps;
проверочные bursts; синхронизация лимитов с другими приложениями; автоповтор
ошибок ключа, billing или иных не-request-rate ошибок; очередь, восстанавливаемая
после перезапуска Core.

## Выход overview

- [ ] Все четыре окна, оба traffic scope и разделение между ними закреплены.
- [ ] Learned state durable, а pending wait process-local.
- [ ] Ручные поля и смысл их нулевых значений сохранены.
- [ ] Числовые параметры калибровки и распознавание rate-limit ответа заданы
      этапом 2 и покрыты детерминированными тестами.
